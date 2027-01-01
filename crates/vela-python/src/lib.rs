//! PyO3 boundary for the standalone compiler. The VM and all its callbacks
//! belong to the invoking thread. Only the returned data crosses this boundary.
mod scene;
mod sdk;
use pyo3::{
    exceptions::PyValueError,
    prelude::*,
    types::{PyBytes, PyDict, PyList},
};
use serde_json::{json, Value as Json};
use std::{cell::RefCell, rc::Rc};
use vela_core::{delivery::media, frontend, Error, Execution, Limits, Node, Options};
use vela_stdlib::audio::export::{self, Pcm};

pyo3::create_exception!(_core, NativeError, PyValueError);

fn native(err: Error) -> PyErr {
    NativeError::new_err(json!(err).to_string())
}

fn bad_option(err: serde_json::Error) -> PyErr {
    PyValueError::new_err(err.to_string())
}

type Failure = Rc<RefCell<Option<PyErr>>>;

fn callback_error(slot: &Failure, err: PyErr) -> Error {
    slot.borrow_mut().get_or_insert(err);
    Error::new(0, "E_CALLBACK", "Python callback failed")
}

fn listener(function: Py<PyAny>, slot: Failure) -> Box<dyn FnMut(&Json) -> vela_core::Result<()>> {
    Box::new(move |event| {
        let data = event.to_string();
        Python::with_gil(|py| function.call1(py, (data,)))
            .map(|_| ())
            .map_err(|err| callback_error(&slot, err))
    })
}

#[pyclass(frozen)]
struct Delivery(vela_core::DeliveryPlan);
#[pymethods]
impl Delivery {
    #[pyo3(signature=(svg,wav))]
    fn verify(&self, svg: Option<&[u8]>, wav: Option<&[u8]>) -> PyResult<Vec<String>> {
        self.0.verify(svg, wav).map_err(native)
    }
}

// A project compilation can be published after all its output files have
// been written successfully. Failed compilations never commit the cache.
#[pyclass(unsendable)]
struct PendingCache(Option<Execution>);

#[pymethods]
impl PendingCache {
    fn commit(&mut self) -> PyResult<()> {
        if let Some(vm) = self.0.as_mut() {
            vm.save_cache().map_err(native)?;
            self.0 = None;
        }
        Ok(())
    }
}

// Preorder rows and arities avoid duplicating the XML tree as nested JSON.
// This also keeps conversion independent of Python's recursion limit.
fn rows<'py>(py: Python<'py>, nodes: &[Node]) -> PyResult<Bound<'py, PyList>> {
    let output = PyList::empty(py);
    let mut stack: Vec<_> = nodes.iter().rev().collect();
    while let Some(n) = stack.pop() {
        let attrs: Vec<_> = n
            .attrs
            .iter()
            .map(|(k, v)| (k, v, *n.offsets.get(k).unwrap_or(&n.at)))
            .collect();
        output.append((
            &n.name,
            &n.namespace,
            attrs,
            n.at,
            &n.value,
            &n.target,
            n.children.len(),
            n.file,
            &n.trace,
            &n.calls,
        ))?;
        stack.extend(n.children.iter().rev());
    }
    Ok(output)
}

#[pyfunction]
#[pyo3(signature=(source,settings_json,cancel=None,on_step=None,observe=None,projection="full"))]
fn run(
    py: Python<'_>,
    source: &str,
    settings_json: &str,
    cancel: Option<Py<PyAny>>,
    on_step: Option<Py<PyAny>>,
    observe: Option<Py<PyAny>>,
    projection: &str,
) -> PyResult<Py<PyDict>> {
    let full = projection == "full";
    let nodes = full || projection == "nodes";
    let mut options: Options = serde_json::from_str(settings_json).map_err(bad_option)?;
    options.steps = on_step.is_some();
    options.observe = observe.is_some();
    py.allow_threads(move || {
        let mut vm = Execution::new(options);
        let slot: Failure = Default::default();
        if let Some(check) = cancel {
            let errors = slot.clone();
            vm.budget.cancel = Some(Box::new(move || {
                Python::with_gil(|py| check.call0(py)?.is_truthy(py))
                    .map_err(|err| callback_error(&errors, err))
            }));
        }
        vm.trace.on_event = on_step.map(|f| listener(f, slot.clone()));
        vm.trace.on_expansion = observe.map(|f| listener(f, slot.clone()));
        let result = vm.compile(vela_core::Output::SVG, source);
        vm.trace.on_event = None;
        vm.trace.on_expansion = None;
        vm.budget.cancel = None;
        if let Some(err) = slot.take() {
            return Err(err);
        }
        let mut meta = json!({});
        if let Err(err) = &result {
            meta["error"] = json!(err);
            meta["diagnostic"] = vm.diagnostic(err);
        }
        let output = result.unwrap_or_default();
        if full {
            meta["manifest"] = if !vm.sources.is_empty() {
                vm.manifest(&output)
            } else {
                json!({})
            };
            meta["timing"] = vm.timing();
            meta["stats"] = json!({
                "version":vm.version,"warnings":vm.trace.warnings,"steps":vm.budget.steps,
                "allocated":vm.budget.allocated,"node_count":vm.budget.node_count,"svg_stats":vm.document.svg_stats,
                "seed":vm.random.seed,"active_seed":vm.random.active_seed,"random_calls":vm.random.random_calls,
                "random_position":vm.random.random_position,"cache_stats":vm.cache_stats,
                "audio_events":vm.audio.events, "panel_count":vm.extension.serial,
                "audio_sample_count":vm.audio.sample_calls, "audio_event_count":vm.audio.events.len(), "source_bytes":vm.source_bytes,
            });
        }
        if !full {
            meta["verification_warnings"]=json!(vm.trace.warnings.iter().filter(|w|w.code=="W_VERIFY_UNKNOWN").map(|w|&w.message).collect::<Vec<_>>());
        }
        let metadata = meta.to_string();
        Python::with_gil(|py| {
            let packet = PyDict::new(py);
            packet.set_item("metadata", metadata)?;
            if full || !nodes { packet.set_item("svg", PyBytes::new(py, &output))?; }
            if nodes || meta.get("error").is_some() {
                packet.set_item(
                    "sources",
                    vm.sources
                        .iter()
                        .map(|s| (&s.name, s.text.as_ref()))
                        .collect::<Vec<_>>(),
                )?;
            }
            if nodes {packet.set_item("nodes", rows(py, &vm.document.nodes)?)?;}
            if full {
                packet.set_item("pcm", PyBytes::new(py, &vm.audio.pcm))?;
                let samples = PyList::empty(py);
                for event in &vm.audio.events {
                    if event.channels.is_none() {
                        samples.append(py.None())?;
                    } else {
                        let bytes = PyBytes::new_with(py, event.pcm.len() * 4, |data| {
                            for (chunk, sample) in data.chunks_exact_mut(4).zip(&event.pcm) {
                                chunk.copy_from_slice(&sample.to_ne_bytes());
                            }
                            Ok(())
                        })?;
                        samples.append(bytes)?;
                    }
                }
                packet.set_item("samples", samples)?;
                if let Some(plan) = vm.delivery_plan() {
                    packet.set_item("delivery", Py::new(py, Delivery(plan))?)?;
                }
                if vm.options.cache.is_some() && meta.get("error").is_none() {
                    packet.set_item("pending", Py::new(py, PendingCache(Some(vm)))?)?;
                }
            }
            Ok(packet.unbind())
        })
    })
}

#[pyfunction]
fn format_source(source: &str, compact: bool) -> PyResult<String> {
    frontend::format_source(source, compact).map_err(native)
}

#[pyfunction]
#[pyo3(signature=(svg, manifest, id, index, path))]
fn locate(
    svg: std::path::PathBuf,
    manifest: Option<std::path::PathBuf>,
    id: Option<String>,
    index: Option<isize>,
    path: Vec<isize>,
) -> PyResult<String> {
    vela_cli::locate(&svg, manifest, id, index, path)
        .map(|value| value.to_string())
        .map_err(|e| PyValueError::new_err(e.to_string()))
}

#[pyfunction]
fn optimize(
    py: Python<'_>,
    source: &str,
    compact: &str,
    options: &str,
    count: Py<PyAny>,
) -> PyResult<(String, String)> {
    let options: Options = serde_json::from_str(options).map_err(bad_option)?;
    py.allow_threads(move || {
        let slot: Failure = Default::default();
        let errors = slot.clone();
        let result = vela_cli::optimize(source, compact, options, move |text: &str| {
            Python::with_gil(|py| count.call1(py, (text,))?.extract::<usize>(py))
                .map_err(|err| callback_error(&errors, err))
        });
        if let Some(err) = slot.take() {
            return Err(err);
        }
        let (text, report) = result.map_err(native)?;
        Ok((text, report.to_string()))
    })
}

// The parser permits many more nested statements than a JSON decoder can
// consume recursively. Keep the AST's expression format, but represent block
// edges as indices into a breadth-first table.
fn syntax_tree(program: frontend::Program) -> Json {
    use frontend::{Block, StmtKind};
    use std::collections::VecDeque;

    let mut pending = VecDeque::from([program.block]);
    let mut blocks = Vec::new();
    while let Some(mut block) = pending.pop_front() {
        let mut child = |body: Block| {
            let index = blocks.len() + pending.len() + 1;
            pending.push_back(body);
            json!({"block_index": index})
        };
        let mut code = Vec::with_capacity(block.code.len());
        for stmt in block.code.drain(..) {
            let kind = match stmt.kind {
                StmtKind::Block(body) => json!({"Block":child(body)}),
                StmtKind::If(test, yes, no) => {
                    json!({"If":[test,child(yes),no.map(&mut child)]})
                }
                StmtKind::Switch(test, cases, body) => json!({"Switch":[test,cases,child(body)]}),
                StmtKind::Loop {
                    kind,
                    init,
                    cond,
                    update,
                    body,
                } => {
                    json!({"Loop":{"kind":kind,"init":init,"cond":cond,"update":update,"body":child(body)}})
                }
                StmtKind::Function {
                    name,
                    params,
                    body,
                    is_macro,
                    external,
                } => {
                    let mut value = json!({"Function":{"name":name,"params":params,"body":child(body),"is_macro":is_macro}});
                    if external {
                        value["Function"]["external"] = json!(true);
                    }
                    value
                }
                StmtKind::Element(name, fields, body) => {
                    json!({"Element":[name,fields,body.map(&mut child)]})
                }
                StmtKind::Setting(name, fields, body) => {
                    json!({"Setting":[name,fields,body.map(&mut child)]})
                }
                other => json!(other),
            };
            code.push(json!({"at":stmt.at,"kind":kind}));
        }
        blocks.push(Json::Array(code));
    }
    json!({"version":program.version, "imports":program.imports, "exports":program.exports, "contracts":program.contracts, "blocks":blocks})
}

#[pyfunction]
fn parse_source(source: &str) -> PyResult<String> {
    let program = frontend::parse(source).map_err(native)?;
    Ok(syntax_tree(program).to_string())
}

#[pyfunction]
fn read_xml<'py>(py: Python<'py>, data: &[u8]) -> PyResult<Bound<'py, PyList>> {
    rows(py, &media::read_xml(data).map_err(native)?)
}

#[pyfunction]
fn import_svg(data: &[u8], compact: bool) -> PyResult<String> {
    media::import_svg(data, compact).map_err(native)
}

type Row = (String, Vec<(String, String)>, String, String, usize);
#[pyfunction]
fn serialize<'py>(py: Python<'py>, rows: Vec<Row>) -> PyResult<Bound<'py, PyBytes>> {
    let mut nodes = Vec::new();
    for (name, attrs, value, target, count) in rows.into_iter().rev() {
        let mut node = Node::new(&name, 0);
        node.attrs.extend(attrs);
        node.value = value;
        node.target = target;
        if count > nodes.len() {
            return Err(PyValueError::new_err("Invalid document tree"));
        }
        node.children = nodes.drain(nodes.len() - count..).rev().collect();
        nodes.push(node);
    }
    nodes.reverse();
    let text = vela_core::serialize(&nodes);
    let bytes = if nodes.first().is_some_and(|n| n.name == "!raw-svg") {
        vela_core::delivery::svg::encode_xml(text, 0).map_err(native)?
    } else {
        text.into_bytes()
    };
    Ok(PyBytes::new(py, &bytes))
}

#[pyfunction]
#[allow(clippy::too_many_arguments)]
#[pyo3(signature=(svg,pcm,rate,timing,limits,format,start,duration=None))]
fn encode<'py>(
    py: Python<'py>,
    svg: &[u8],
    pcm: &[u8],
    rate: usize,
    timing: &str,
    limits: &str,
    format: &str,
    start: f64,
    duration: Option<f64>,
) -> PyResult<(Bound<'py, PyBytes>, String)> {
    let visual: Json = serde_json::from_str(timing).map_err(bad_option)?;
    let limits: Limits = serde_json::from_str(limits).map_err(bad_option)?;
    let (data, report) = py
        .allow_threads(|| {
            export::encode(
                svg,
                Pcm::full(pcm),
                rate,
                &visual,
                &limits,
                format,
                start,
                duration,
                None,
                media::validate_player,
            )
        })
        .map_err(native)?;
    Ok((PyBytes::new(py, &data), report.to_string()))
}

#[pyfunction]
fn cli<'py>(
    py: Python<'py>,
    args: Vec<String>,
    stdin: &[u8],
) -> (i32, Bound<'py, PyBytes>, Bound<'py, PyBytes>) {
    let (code, out, err) = py.allow_threads(move || vela_cli::execute(args, stdin));
    (code, PyBytes::new(py, &out), PyBytes::new(py, &err))
}

#[pyfunction]
fn arguments<'py>(
    py: Python<'py>,
    args: Vec<String>,
) -> Option<(i32, Bound<'py, PyBytes>, Bound<'py, PyBytes>)> {
    let (status, out, err) = vela_cli::arguments(args)?;
    Some((status, PyBytes::new(py, &out), PyBytes::new(py, &err)))
}

#[pyfunction]
fn needs_stdin(args: Vec<String>) -> bool {
    vela_cli::needs_stdin(args)
}

#[pyfunction]
fn main(py: Python<'_>, args: Vec<String>) -> PyResult<i32> {
    use std::io::{self, Write};
    py.allow_threads(move || {
        let status = vela_cli::run(args);
        io::stdout().flush()?;
        io::stderr().flush()?;
        Ok(status)
    })
}

#[pymodule]
fn _core(m: &Bound<'_, PyModule>) -> PyResult<()> {
    sdk::install(m)?;
    m.add_class::<scene::RevisionHandle>()?;
    m.add("NativeError", m.py().get_type::<NativeError>())?;
    m.add_function(wrap_pyfunction!(cli, m)?)?;
    m.add_function(wrap_pyfunction!(locate, m)?)?;
    m.add_function(wrap_pyfunction!(needs_stdin, m)?)?;
    m.add_function(wrap_pyfunction!(arguments, m)?)?;
    m.add_function(wrap_pyfunction!(main, m)?)?;
    m.add("VERSION", frontend::VERSION)?;
    m.add_function(wrap_pyfunction!(run, m)?)?;
    m.add_function(wrap_pyfunction!(optimize, m)?)?;
    m.add_function(wrap_pyfunction!(format_source, m)?)?;
    m.add_function(wrap_pyfunction!(parse_source, m)?)?;
    m.add_function(wrap_pyfunction!(read_xml, m)?)?;
    m.add_function(wrap_pyfunction!(import_svg, m)?)?;
    m.add_function(wrap_pyfunction!(serialize, m)?)?;
    m.add_function(wrap_pyfunction!(encode, m)?)?;
    Ok(())
}
