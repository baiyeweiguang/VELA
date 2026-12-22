use crate::syntax::StmtKind;
use crate::*;
use serde_json::json;

type Hook = Box<dyn FnMut(&Json) -> Result<()>>;
/// Wall-clock profiling is opt-in and stays outside cached logical costs.
#[derive(Default)]
pub(crate) struct RenderTimings {
    pub collect: std::time::Duration,
    pub kernel: std::time::Duration,
    pub assemble: std::time::Duration,
}

pub struct Vm {
    pub(crate) verification: verify::State,
    pub(crate) render_timings: RenderTimings,
    pub render_stats: render::Stats,
    pub(crate) counts: report::Counts,
    pub(crate) step_refs: report::References,
    pub(crate) numeric_engine: crate::exec::Numeric,
    pub(crate) cache: crate::incremental::Cache,
    pub bridge: Option<crate::javascript::Bridge>,
    pub js_modules: Vec<Json>,
    pub image_resources: Vec<Json>,
    pub audio_resources: Vec<Json>,
    pub via: Vec<Option<(usize, usize)>>,
    pub source_bytes: usize,
    pub module_depth: usize,
    pub version: String,
    pub cancel: Option<Box<dyn FnMut() -> Result<bool>>>,
    pub on_event: Option<Hook>,
    pub on_expansion: Option<Hook>,
    callback_error: Option<Error>,

    pub options: Options,
    pub limits: Limits,
    pub steps: usize,
    pub allocated: usize,
    // Remaining prepaid allocation for one interpreted scalar sample.
    pub(crate) sample_scratch: usize,
    pub call_files: Vec<usize>,
    pub stack: Vec<(String, usize)>,
    pub file: usize,
    pub sources: Vec<Source>,
    pub globals: Env,
    pub initializing_module: bool,
    pub space: space3d::Space,
    pub clock: Option<Clock>,
    pub sample: Option<(f64, usize, bool)>,
    pub nodes: Vec<Node>,
    pub canvas: Attrs,
    pub canvas_active: bool,
    pub cache_stats: Json,
    pub svg_stats: indexmap::IndexMap<String, usize>,
    pub warnings: Vec<Error>,
    pub output_bytes: usize,
    pub node_count: usize,
    pub random_calls: u64,
    pub random_position: u64,
    pub seed: Option<u64>,
    pub active_seed: Option<u64>,
    pub snapshots: Vec<(usize, Vec<u8>)>,
    pub events: Vec<Json>,
    pub expansions: Vec<Json>,
    pub audio: audio::Audio,
    pub(crate) actual_ns: Vec<Attrs>,
    pub(crate) namespaces: Vec<Attrs>,
    pub(crate) preceding: Vec<Vec<Node>>,
    pub(crate) parents: Vec<Node>,
    pub(crate) scope_ids: Vec<Json>,
    pub(crate) next_id: usize,
    pub(crate) frames: Vec<Json>,
    pub pending: Vec<String>,
    pub duplicates: Vec<(String, usize)>,
    pub opaque: bool,
    pub(crate) macro_ns: HashMap<(usize, usize), Attrs>,
}
impl Drop for Vm {
    fn drop(&mut self) {
        self.globals.release()
    }
}
impl Vm {
    pub fn new(options: Options) -> Self {
        let globals = Env::new(None);
        builtins::globals(&globals);
        globals.define("sampleRate", Value::Num(options.sample_rate as f64), false);
        Self {
            verification: Default::default(),
            counts: Default::default(),
            step_refs: Default::default(),
            numeric_engine: Default::default(),
            cache: Default::default(),
            bridge: None,
            js_modules: vec![],
            image_resources: vec![],
            audio_resources: vec![],
            via: vec![None],
            source_bytes: 0,
            module_depth: 0,
            version: syntax::VERSION.into(),
            render_stats: Default::default(),
            render_timings: Default::default(),
            cancel: None,
            on_event: None,
            on_expansion: None,
            callback_error: None,
            seed: options.seed,
            active_seed: options.seed,
            limits: options.limits.clone(),
            options,
            globals,
            call_files: vec![],
            stack: vec![],
            file: 0,
            sources: vec![],
            initializing_module: false,
            steps: 0,
            allocated: 0,
            sample_scratch: 0,
            output_bytes: 0,
            node_count: 0,
            random_calls: 0,
            random_position: 0,
            space: Default::default(),
            clock: None,
            sample: None,
            canvas: Attrs::new(),
            canvas_active: false,
            nodes: vec![],
            cache_stats: json!({}),
            svg_stats: Default::default(),
            warnings: vec![],
            snapshots: vec![],
            events: vec![],
            expansions: vec![],
            audio: Default::default(),
            actual_ns: vec![],
            namespaces: vec![],
            preceding: vec![],
            parents: vec![],
            scope_ids: vec![],
            next_id: 0,
            frames: vec![],
            pending: vec![],
            duplicates: vec![],
            opaque: false,
            macro_ns: HashMap::new(),
        }
    }
    pub fn exceeded(&self, at: usize, name: &str, n: usize) -> Error {
        let limit = self.limits.get(name).unwrap_or(0);
        let unit = match name {
            "steps" => 1_000_000,
            "allocation" => 1 << 20,
            _ => 0,
        };
        let count = |v: usize| {
            if unit > 0 && v >= unit && v % unit == 0 {
                format!("{}M", v / unit)
            } else {
                v.to_string()
            }
        };
        let option = format!("--max-{}", name.replace('_', "-"));
        let mut err = Error::new(
            at,
            "E_BUDGET",
            format!(
                "Budget exceeded for {name}, used {}, limit {} ({option})",
                count(n),
                count(limit)
            ),
        );
        err.details.insert(
            "budget".into(),
            json!({"metric":name,"used":n,"limit":limit,"option":option}),
        );
        err
    }
    #[inline]
    pub fn charge(&mut self, at: usize, steps: usize, size: usize) -> Result<()> {
        if let Some(err) = self.callback_error.take() {
            return Err(err);
        }
        self.steps = self.steps.saturating_add(steps);
        let reused = self.sample_scratch.min(size);
        self.sample_scratch -= reused;
        self.allocated = self.allocated.saturating_add(size - reused);
        if self.steps > self.limits.steps {
            return Err(self.exceeded(at, "steps", self.steps));
        }
        if self.allocated > self.limits.allocation {
            return Err(self.exceeded(at, "allocation", self.allocated));
        }
        if let Some(callback) = self.cancel.as_mut() {
            if callback()? {
                return Err(Error::new(at, "E_BUDGET", "Compilation canceled"));
            }
        }
        Ok(())
    }
    pub fn capacity(&mut self, n: usize, at: usize, added: usize) -> Result<()> {
        if n > self.limits.array {
            return Err(self.exceeded(at, "array", n));
        }
        self.charge(at, added, added.saturating_mul(32))
    }
    pub fn reset_random(&mut self, seed: u64) {
        self.seed.get_or_insert(seed);
        self.active_seed = Some(seed);
        self.random_position = 0;
    }
    pub fn random(&mut self) -> f64 {
        if self.seed.is_none() {
            use std::hash::{BuildHasher, Hasher};
            let seed = std::collections::hash_map::RandomState::new()
                .build_hasher()
                .finish()
                & ((1 << 53) - 1);
            self.reset_random(seed);
        }
        self.random_calls += 1;
        self.random_position += 1;
        let mut z = self
            .active_seed
            .unwrap()
            .wrapping_add(self.random_position.wrapping_mul(0x9E3779B97F4A7C15));
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        ((z ^ (z >> 31)) >> 11) as f64 / ((1u64 << 53) as f64)
    }
    pub fn set_seed(&mut self, value: Option<Value>, at: usize) -> Result<()> {
        if self.initializing_module {
            return Err(Error::new(
                at,
                "E_MODULE",
                "Cannot reset the random sequence during module initialization",
            ));
        }
        if let Some(value) = value {
            let n = value
                .as_num()
                .filter(|x| x.fract() == 0.)
                .ok_or_else(|| Error::new(at, "E_TYPE", "!seed requires a finite integer"))?;
            if !(0.0..9007199254740992.).contains(&n) {
                return Err(Error::new(
                    at,
                    "E_TYPE",
                    "seed must be an integer from 0 to 9007199254740991",
                ));
            }
            self.reset_random(n as u64)
        } else {
            self.random_position = 0;
            self.active_seed = self.seed;
        }
        Ok(())
    }
    pub fn computed(&mut self, kind: &str, at: usize) -> Result<()> {
        if self.scope_ids.is_empty() {
            self.event("computed", kind, at);
        }
        Ok(())
    }
    pub fn event(&mut self, kind: &str, name: &str, at: usize) {
        if kind == "node" && self.in_scene() {
            return;
        }
        if self.options.steps {
            let mut e = json!({"pending":self.pending,"kind":kind,"name":name,"offset":at,"steps":self.steps,"calls":self.stack,"active_seed":self.active_seed,"random_position":self.random_position,"runtime_checked":false});
            if let Some(s) = self.sources.get(self.file) {
                e.as_object_mut()
                    .unwrap()
                    .extend(s.position(at).as_object().unwrap().clone())
            }
            if kind == "sound" {
                if let Some(event) = self.audio.events.last() {
                    e["event_index"] = json!(event.index);
                    e["track"] = json!(event.track);
                    e["start_frame"] = json!(event.start);
                    e["frames"] = json!(event.frames);
                    e["channels"] = json!(event.channels);
                    e["status"] = json!(if event.channels.is_some() {
                        "sampled"
                    } else {
                        "skipped"
                    });
                }
            }
            if self.options.snapshots || self.on_event.is_some() {
                if self.options.snapshots && matches!(kind, "node" | "document") {
                    let bytes = stacker::maybe_grow(4 << 20, 8 << 20, || {
                        let mut nodes = self.nodes.clone();
                        for (mut parent, mut siblings) in self
                            .parents
                            .iter()
                            .cloned()
                            .zip(self.preceding.iter().cloned())
                            .rev()
                        {
                            parent.children = nodes;
                            siblings.push(parent);
                            nodes = siblings;
                        }
                        serialize(&nodes).into_bytes()
                    });
                    self.snapshots.push((self.events.len(), bytes));
                }
                if let Some(callback) = self.on_event.as_mut() {
                    let mut event = e.clone();
                    event["nodes"] = svg::flat_open(&self.parents, &self.preceding, &self.nodes);
                    if let Err(error) = callback(&event) {
                        self.callback_error = Some(error);
                    }
                }
            }
            self.events.push(e)
        }
    }
    pub fn capture(&mut self, err: &mut Error, env: &Env) {
        err.file.get_or_insert(self.file);
        if err.stack.is_empty() {
            err.stack.clone_from(&self.stack);
            err.call_files.clone_from(&self.call_files);
        }
        // Keep the innermost occurrence of every binding while unwinding
        // macro calls. The caller can supply loop indices outside its closure.
        if err
            .details
            .get("bindings")
            .and_then(Json::as_object)
            .is_some_and(|b| b.len() >= 12)
        {
            return;
        }
        let bindings = env.bindings(true);
        if !bindings.is_empty() {
            if let Some(values) = err
                .details
                .entry("bindings")
                .or_insert_with(|| json!({}))
                .as_object_mut()
            {
                for (name, value) in bindings {
                    if values.len() >= 12 {
                        break;
                    }
                    values.entry(name).or_insert(value);
                }
            }
        }
    }
    pub fn invoke_extension(
        &mut self,
        name: &str,
        args: Vec<Value>,
        receiver: Value,
        at: usize,
    ) -> Result<Value> {
        match name {
            "camera.project" => space3d::invoke(self, name, args, receiver, at),
            "getCTM" | "getLocalMatrix" if self.in_space() => {
                space3d::invoke(self, name, args, receiver, at)
            }
            "getCTM" | "getLocalMatrix" => self.transform_query(name, args, at),
            n if n.starts_with("js.") => self.js_call(n, args, at),
            "image.read" => self.read_image(args, at),
            _ if audio::EXPORTS.contains(&name) || matches!(receiver, Value::Wave(_)) => {
                audio::invoke(self, name, args, receiver, at)
            }
            _ => model::invoke(self, name, args, receiver, at),
        }
    }
}

impl Vm {
    /// Compile a single entry. A new Vm is used per build. Even if a callback
    /// aborts execution, the child process and captured scopes are released.
    pub fn compile(&mut self, source: &str) -> Result<Vec<u8>> {
        let result = self.compile_entry(source);
        self.bridge.take();
        self.audio.release_working_set();
        self.numeric_engine.release_working_set();
        self.globals.release();
        if let Some(error) = self.callback_error.take() {
            return Err(error);
        }
        result.map_err(|mut e| {
            e.file.get_or_insert(self.file);
            e
        })
    }
    fn compile_entry(&mut self, source: &str) -> Result<Vec<u8>> {
        if !self.sources.is_empty() {
            return Err(Error::new(
                0,
                "E_TYPE",
                "Create a fresh compiler for each entry",
            ));
        }
        self.source_bytes = source.len();
        if source.len() > self.limits.source_bytes {
            return Err(self.exceeded(0, "source_bytes", source.len()));
        }
        self.sources.push(Source::new(
            self.options.filename.clone(),
            source.to_owned(),
        ));
        if let Some(root) = self.options.module_root.as_mut() {
            *root = root
                .canonicalize()
                .map_err(|_| Error::new(0, "E_IMPORT_PATH", "Invalid project directory"))?;
        }
        if !(1..=64).contains(&self.options.jobs)
            || !matches!(self.options.svg_target.as_str(), "portable" | "chromium")
            || self.options.svg_target == "chromium"
                && (!self.options.optimize_2d || self.options.optimization != 2)
            || self.options.seed.is_some_and(|s| s >= 1 << 53)
            || self.options.projection_digits > 6
            || self.options.optimization > 2
            || self
                .options
                .visual_error
                .is_some_and(|e| self.options.optimization != 2 || !e.is_finite() || e <= 0.)
            || self.options.optimize_2d && self.options.optimization == 0
            || !matches!(self.options.sample_rate, 44100 | 48000)
            || self.options.tracks.iter().any(|n| *n >= 256)
        {
            return Err(Error::new(0, "E_TYPE", "Invalid compiler options"));
        }
        if self.options.optimization == 2 && self.options.visual_error.is_none() {
            self.options.visual_error = Some(0.15);
        }
        if self.options.steps {
            self.options.svg_only = false
        }
        let end = source.chars().count();
        self.charge(0, 0, 4 * end)?;
        let mut program = syntax::parse(source)?;
        self.prepare_contracts(&mut program)?;
        self.version.clone_from(&program.version);
        self.opaque = matches!(
            program.block.code.first().map(|s| &s.kind),
            Some(StmtKind::Raw(_))
        );
        if self.opaque && self.options.strict_svg {
            return Err(Error::new(
                0,
                "E_SVG_VALUE",
                "Structured SVG validation is unavailable for whole-document !raw-svg",
            ));
        }
        let library =
            !program.exports.is_empty() && program.block.code.iter().all(modules::declaration);
        if library && !self.verification.library_compatible() {
            return Err(Error::new(
                0,
                "E_MODULE",
                "Libraries may declare only !verify ideal contracts",
            ));
        }
        if self.options.svg_only {
            self.audio.analyze(&program.block);
        }
        self.run_project(program, library)?;
        if library {
            if self.options.check {
                self.verify_build(&[])?;
                return Ok(vec![]);
            }
            return Err(Error::new(
                0,
                "E_MODULE",
                "Library files have no canvas. Compile the entry file that imports this library",
            ));
        }
        if !self.opaque && !self.nodes.iter().any(Node::is_element) {
            return Err(Error::new(end, "E_XML", "Missing svg root element"));
        }
        self.references()?;
        self.count_expansions();
        svg::optimize::finish(self)?;
        let text = serialize(&self.nodes);
        let mut output = if self.opaque {
            svg::validation::encode_xml(text, self.nodes.first().map_or(0, |node| node.at))?
        } else {
            text.into_bytes()
        };
        if output.len() > self.limits.output {
            return Err(self.exceeded(end, "output", output.len()));
        }
        if !self.options.svg_only {
            self.mix_audio()?;
        }
        self.compact_verified(&mut output);
        self.verify_build(&output)?;
        self.event("document", "", end);
        Ok(output)
    }
}
