//! Synchronous host calls into the same execution as the VELA caller.
use super::{native, Failure, NativeError};
use pyo3::{
    exceptions::PyRuntimeError,
    prelude::*,
    types::{PyBool, PyBytes, PyEllipsis},
    IntoPyObjectExt,
};
use std::{cell::Cell, rc::Rc};
use vela_core::{
    callback::Context,
    program::{ExternRegistry, InstanceValue as V, ProgramInstance},
    scene::{SceneProgram, Time},
    Error, Execution, Options, Output, Program,
};

#[pyclass(unsendable)]
#[derive(Clone)]
struct Raw(V);

#[pymethods]
impl Raw {
    #[new]
    fn new(x: &Bound<'_, PyAny>) -> PyResult<Self> {
        Ok(Self(if x.is_none() {
            V::Null
        } else if x.is_instance_of::<PyEllipsis>() {
            V::Undefined
        } else if x.is_instance_of::<PyBool>() {
            V::Bool(x.extract()?)
        } else if let Ok(s) = x.extract::<String>() {
            V::String(s)
        } else {
            V::Number(x.extract()?)
        }))
    }
    fn unpack(slf: PyRef<'_, Self>, py: Python<'_>) -> PyResult<PyObject> {
        match &slf.0 {
            V::Null => Ok(py.None()),
            V::Undefined => Ok(py.Ellipsis()),
            V::Number(n) => n.into_py_any(py),
            V::Bool(b) => b.into_py_any(py),
            V::String(s) => s.into_py_any(py),
            V::Handle(_) => slf.into_py_any(py),
        }
    }
}

fn values(args: Vec<Raw>) -> Vec<V> {
    args.into_iter().map(|v| v.0).collect()
}

// A Python object can outlive its callback. Revoke the loan before returning
// to the VM, including during unwinding. No reference escapes with the object.
type Loan = Rc<Cell<*mut ()>>;
struct Revoke(Loan);
impl Drop for Revoke {
    fn drop(&mut self) {
        self.0.set(std::ptr::null_mut());
    }
}
#[pyclass(unsendable)]
struct Scope(Loan);
impl Scope {
    fn enter<T>(cx: &mut Context<'_>, run: impl FnOnce(Self) -> PyResult<T>) -> PyResult<T> {
        let guard = Revoke(Rc::new(Cell::new(std::ptr::from_mut(cx).cast())));
        run(Self(guard.0.clone()))
    }
    fn with<T>(
        &mut self,
        run: impl FnOnce(&mut Context<'_>) -> vela_core::Result<T>,
    ) -> PyResult<T> {
        let ptr = self.0.get();
        if ptr.is_null() {
            return Err(PyRuntimeError::new_err("Expired callback scope"));
        }
        // SAFETY: enter exclusively borrows cx for this synchronous call and
        // Revoke clears the sole Scope's pointer before that borrow ends.
        // PyO3 enforces thread confinement and an exclusive PyRefMut throughout
        // each operation. Reentry gets a new child scope, never this borrow.
        run(unsafe { &mut *ptr.cast::<Context<'_>>() }).map_err(native)
    }
}
#[pymethods]
impl Scope {
    fn retain(&mut self, v: Raw) -> PyResult<Raw> {
        self.with(|cx| cx.retain(&v.0)).map(Raw)
    }
    fn kind(&mut self, v: Raw) -> PyResult<String> {
        self.with(|cx| cx.kind(&v.0)).map(|k| format!("{k:?}"))
    }
    fn same(&mut self, a: Raw, b: Raw) -> PyResult<bool> {
        self.with(|cx| cx.same(&a.0, &b.0))
    }
    fn get(&mut self, v: Raw, key: &str) -> PyResult<Raw> {
        self.with(|cx| cx.get(&v.0, key)).map(Raw)
    }
    fn set(&mut self, v: Raw, key: &str, x: Raw) -> PyResult<()> {
        self.with(|cx| cx.set(&v.0, key, &x.0))
    }
    fn array(&mut self, args: Vec<Raw>) -> PyResult<Raw> {
        self.with(|cx| cx.array(&values(args))).map(Raw)
    }
    fn object(&mut self) -> PyResult<Raw> {
        self.with(|cx| cx.object()).map(Raw)
    }
    fn construct(&mut self, name: &str, args: Vec<Raw>) -> PyResult<Raw> {
        self.with(|cx| cx.construct(name, &values(args))).map(Raw)
    }
    fn call(&mut self, f: Raw, args: Vec<Raw>) -> PyResult<Raw> {
        self.with(|cx| cx.call(&f.0, &values(args))).map(Raw)
    }
    fn method(&mut self, v: Raw, name: &str, args: Vec<Raw>) -> PyResult<Raw> {
        self.with(|cx| cx.method(&v.0, name, &values(args)))
            .map(Raw)
    }
    fn identity(&mut self, v: Raw) -> PyResult<Raw> {
        self.with(|cx| cx.identity(&v.0)).map(Raw)
    }
    fn inspect(&mut self, v: Raw, opts: Raw) -> PyResult<Raw> {
        self.with(|cx| cx.inspect(&v.0, &opts.0)).map(Raw)
    }
    fn bytes(&mut self, data: &[u8]) -> PyResult<Raw> {
        self.with(|cx| cx.bytes(data)).map(Raw)
    }
    fn typed_view(
        &mut self,
        storage: Raw,
        kind: char,
        base: pyo3::buffer::PyBuffer<u8>,
        view: pyo3::buffer::PyBuffer<u8>,
        count: usize,
    ) -> PyResult<Raw> {
        // Both PyBuffers pin their exporters. Only compute a displacement,
        // never expose or dereference their addresses.
        let offset = (view.buf_ptr() as usize)
            .checked_sub(base.buf_ptr() as usize)
            .filter(|&i| i <= base.len_bytes() && view.len_bytes() <= base.len_bytes() - i)
            .ok_or_else(|| pyo3::exceptions::PyBufferError::new_err("Unrelated buffer exporter"))?;
        self.with(|cx| {
            cx.typed_view(&storage.0, kind, offset, count)
                .map_err(|mut e| {
                    if e.code == "E_HOST" {
                        e.code = "E_INPUT".into();
                    }
                    e
                })
        })
        .map(Raw)
    }
    fn view_info(&mut self, v: Raw) -> PyResult<(char, usize, usize)> {
        self.with(|cx| cx.view_info(&v.0))
    }
    fn same_storage(&mut self, a: Raw, b: Raw) -> PyResult<bool> {
        self.with(|cx| cx.same_storage(&a.0, &b.0))
    }
    fn utf16(&mut self, units: Vec<u16>) -> PyResult<Raw> {
        self.with(|cx| cx.utf16(&units)).map(Raw)
    }
    fn units(&mut self, v: Raw) -> PyResult<Vec<u16>> {
        self.with(|cx| cx.units(&v.0))
    }
    fn matrix(&mut self, data: Vec<f64>) -> PyResult<Raw> {
        self.with(|cx| cx.matrix(&data)).map(Raw)
    }
    fn elements(&mut self, v: Raw) -> PyResult<Vec<f64>> {
        self.with(|cx| cx.elements(&v.0))
    }
    fn buffer<'py>(
        &mut self,
        py: Python<'py>,
        v: Raw,
        start: usize,
        count: usize,
    ) -> PyResult<(char, Bound<'py, PyBytes>)> {
        let (k, data) = self.with(|cx| cx.buffer(&v.0, start, count))?;
        Ok((k, PyBytes::new(py, &data)))
    }
}

fn failure(py: Python<'_>, slot: &Failure, err: PyErr) -> Error {
    if err.is_instance_of::<NativeError>(py) {
        if let Ok(e) = serde_json::from_str(&err.value(py).to_string()) {
            return e;
        }
    }
    if err.is_instance_of::<TransferError>(py) {
        if let Ok((code, message)) = err
            .value(py)
            .getattr("args")
            .and_then(|a| a.extract::<(String, String)>())
        {
            slot.replace(err.cause(py));
            return Error::new(0, &code, message);
        }
    }
    let e = Error::new(0, "E_HOST", err.to_string());
    slot.replace(Some(err));
    e
}

pyo3::create_exception!(_core, TransferError, pyo3::exceptions::PyValueError);

type Binding = (String, String, usize, Vec<String>);
#[pyclass(unsendable)]
struct Host {
    vm: Execution,
    program: Program,
    options: Options,
    registry: ExternRegistry,
    slot: Failure,
    instance: Option<ProgramInstance>,
    scene: Option<SceneProgram>,
}
fn checked<T>(
    py: Python<'_>,
    vm: &Execution,
    slot: &Failure,
    result: vela_core::Result<T>,
) -> PyResult<T> {
    let cause = slot.take();
    result.map_err(|e| {
        let err = native(e.clone());
        let _ = err
            .value(py)
            .setattr("report", vm.diagnostic(&e).to_string());
        err.set_cause(py, cause);
        err
    })
}
#[pymethods]
impl Host {
    #[new]
    fn new(
        py: Python<'_>,
        source: &str,
        archive: bool,
        settings: &str,
        bindings: Vec<Binding>,
        dispatch: PyObject,
    ) -> PyResult<Self> {
        let options: Options = serde_json::from_str(settings).map_err(super::bad_option)?;
        let slot = Failure::default();
        let mut registry = ExternRegistry::default();
        for (index, (module, name, n, grants)) in bindings.into_iter().enumerate() {
            let weak = dispatch.clone_ref(py);
            let errors = slot.clone();
            let keys = grants.iter().map(String::as_str).collect::<Vec<_>>();
            registry
                .register_in(&module, &name, n, &keys, move |cx, args| {
                    Python::with_gil(|py| {
                        Scope::enter(cx, |scope| {
                            let args = args.iter().cloned().map(Raw).collect::<Vec<_>>();
                            weak.call0(py)?
                                .call1(py, (scope, index, args))?
                                .extract::<Raw>(py)
                        })
                        .map(|x| x.0)
                        .map_err(|e| failure(py, &errors, e))
                    })
                })
                .map_err(native)?;
        }
        let mut vm = Execution::new(options.clone());
        vm.set_externs(&registry);
        let p = if archive {
            vm.load_program(source)
        } else {
            vm.prepare(source)
        };
        let program = checked(py, &vm, &slot, p)?;
        Ok(Self {
            vm,
            options,
            slot,
            registry,
            program,
            instance: None,
            scene: None,
        })
    }
    fn build<'py>(&mut self, py: Python<'py>) -> PyResult<Bound<'py, PyBytes>> {
        let r = self.vm.run_program(Output::PROGRAM, &self.program);
        Ok(PyBytes::new(py, &checked(py, &self.vm, &self.slot, r)?))
    }
    fn run(&mut self, py: Python<'_>, args: Vec<String>) -> PyResult<(u8, String)> {
        let r = self.vm.run_script(&self.program, args);
        let (code, data) = checked(py, &self.vm, &self.slot, r)?;
        Ok((code, String::from_utf8(data)?))
    }
    fn svg(&mut self, py: Python<'_>) -> PyResult<String> {
        let r = self.vm.run_program(Output::EXPORT, &self.program);
        Ok(String::from_utf8(checked(py, &self.vm, &self.slot, r)?)?)
    }
    fn audio(&mut self, py: Python<'_>, start: f64, duration: f64) -> PyResult<Vec<Vec<f32>>> {
        self.vm
            .audio_window(start, Some(duration), None)
            .map_err(native)?;
        let r = self.vm.run_program(Output::AUDIO, &self.program);
        checked(py, &self.vm, &self.slot, r)?;
        Ok(self
            .vm
            .audio
            .events
            .iter()
            .map(|e| e.pcm.to_vec())
            .collect())
    }
    fn bind(&mut self, py: Python<'_>) -> PyResult<()> {
        let r = self
            .vm
            .run_program(Output::scene(Time(0, 1)), &self.program);
        self.scene = Some(checked(py, &self.vm, &self.slot, r)?);
        Ok(())
    }
    fn frame<'py>(&self, py: Python<'py>, num: i64, den: u64) -> PyResult<Bound<'py, PyBytes>> {
        let scene = self
            .scene
            .as_ref()
            .ok_or_else(|| PyRuntimeError::new_err("No scene"))?;
        let (_, image) = scene
            .frame(Time(num, den), None, None, &mut Default::default())
            .map_err(|e| native(vela_core::scene::source_error(self.program.source(), e)))?;
        Ok(PyBytes::new(py, &image.pixels))
    }
    fn start(&mut self, py: Python<'_>, allocation: usize) -> PyResult<()> {
        let r = ProgramInstance::with_externs(
            &self.program,
            self.options.clone(),
            allocation,
            &self.registry,
        );
        self.instance = Some(checked(py, &self.vm, &self.slot, r)?);
        Ok(())
    }
    fn reset(&mut self, py: Python<'_>) -> PyResult<()> {
        let r = self.active()?.reset();
        checked(py, &self.vm, &self.slot, r)
    }
    fn take_stdout(&mut self) -> PyResult<Vec<u8>> {
        Ok(self.active()?.take_stdout())
    }
    #[pyo3(signature=(weak,))]
    fn set_cancel(&mut self, weak: Option<PyObject>) -> PyResult<()> {
        let slot = self.slot.clone();
        let instance = self.active()?;
        if let Some(weak) = weak {
            instance.set_cancel(Some(Box::new(move || {
                Python::with_gil(|py| {
                    weak.call0(py)
                        .and_then(|owner| owner.call_method0(py, "_cancel"))
                        .and_then(|x| x.is_truthy(py))
                        .map_err(|e| failure(py, &slot, e))
                })
            })));
        } else {
            instance.set_cancel(None);
        }
        Ok(())
    }
    fn collect(&mut self) -> PyResult<()> {
        self.active()?.collect();
        Ok(())
    }
    fn call(&mut self, py: Python<'_>, name: &str, args: Vec<Raw>, time: f64) -> PyResult<Raw> {
        let r = self.active()?.call(name, &values(args), time);
        checked(py, &self.vm, &self.slot, r).map(Raw)
    }
    fn scope(&mut self, py: Python<'_>, f: PyObject, time: f64) -> PyResult<PyObject> {
        let slot = self.slot.clone();
        let mut out = py.None();
        let r = self.active()?.with_values(time, |cx| {
            out = Scope::enter(cx, |scope| f.call1(py, (scope,)))
                .map_err(|e| failure(py, &slot, e))?;
            Ok(V::Undefined)
        });
        checked(py, &self.vm, &self.slot, r)?;
        Ok(out)
    }
}
impl Host {
    fn active(&mut self) -> PyResult<&mut ProgramInstance> {
        self.instance
            .as_mut()
            .ok_or_else(|| PyRuntimeError::new_err("No active instance"))
    }
}

pub fn install(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add("TransferError", m.py().get_type::<TransferError>())?;
    m.add_class::<Host>()?;
    m.add_class::<Raw>()
}
