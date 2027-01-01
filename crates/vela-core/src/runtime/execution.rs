//! Mutable state belongs to one execution. Shared programs and revisions
//! contain no lexical cells, callbacks or host process handles.
use super::{binding_state::BindingState, observation};
use super::{providers::Providers, DomainState};
use crate::*;
type Hook = Box<dyn FnMut(&Json) -> Result<()>>;
pub use vela_stdlib::host::{Budget, RenderTimings};
#[derive(Default)]
pub struct VectorOutput {
    #[cfg(feature = "scene")]
    pub(crate) retime: Option<Box<crate::scene::lower::retime::Plan>>,
    pub(crate) vector_missing: bool,
    pub nodes: Vec<Node>,
    pub canvas: Attrs,
    pub canvas_active: bool,
    pub(crate) actual_ns: Vec<Attrs>,
    pub(crate) namespaces: Vec<Attrs>,
    pub(crate) preceding: Vec<Vec<Node>>,
    pub(crate) parents: Vec<Node>,
    pub svg_stats: indexmap::IndexMap<String, usize>,
    pub(crate) macro_ns: HashMap<(usize, usize), Attrs>,
    pub opaque: bool,
    pub pending: Vec<String>,
    pub duplicates: Vec<(String, usize)>,
}
#[derive(Default)]
pub struct Host {
    pub(crate) externs: crate::program::externs::Bindings,
    pub(crate) stdout: Vec<u8>,
    pub image_resources: Vec<Json>,
    pub audio_resources: Vec<Json>,
}
#[derive(Default)]
pub struct Trace {
    pub on_event: Option<Hook>,
    pub on_expansion: Option<Hook>,
    pub(crate) counts: report::Counts,
    pub(crate) step_refs: report::References,
    pub snapshots: Vec<(usize, Vec<u8>)>,
    pub events: Vec<Json>,
    pub expansions: Vec<Json>,
    pub(crate) scope_ids: Vec<Json>,
    pub(crate) next_id: usize,
    pub(crate) frames: Vec<Json>,
    pub(crate) frame_runs: Vec<crate::report::FrameRun>,
    pub warnings: Vec<Error>,
}
#[derive(Default)]
pub struct RandomStream {
    pub(crate) fallback: std::sync::Arc<std::sync::OnceLock<u64>>,
    pub seed: Option<u64>,
    pub active_seed: Option<u64>,
    pub random_position: u64,
    pub random_calls: u64,
}
pub struct Execution {
    pub(crate) external: crate::callback::State,
    pub(crate) logical: Option<Box<super::logical::Table>>,
    pub(crate) collecting: Option<Vec<Value>>,
    pub random: RandomStream,
    pub trace: Trace,
    pub host: Host,
    pub document: VectorOutput,
    pub budget: Budget,
    /// Work duration in seconds, fixed when parameters are bound.
    pub duration: Option<f64>,
    pub(crate) library_input: Value,
    pub(crate) observation: observation::Context,
    pub(crate) verification: verify::State,
    pub(crate) render_timings: RenderTimings,
    pub render_stats: vela_stdlib::binding::Counters,
    pub(crate) numeric_engine: crate::runtime::Numeric,
    pub(crate) cache: crate::cache::Cache,
    pub via: Vec<Option<(usize, usize)>>,
    pub source_bytes: usize,
    pub module_depth: usize,
    pub version: String,

    pub options: Options,
    pub call_files: Vec<usize>,
    pub stack: Vec<(String, usize)>,
    pub file: usize,
    pub sources: Vec<Source>,
    pub(crate) binding: BindingState,
    pub(crate) target: Target,
    #[cfg(feature = "scene")]
    pub(crate) region_slots: Vec<runtime::draw::regions::Slot>,
    #[cfg(feature = "scene")]
    pub(crate) region_skip: Option<Vec<Option<runtime::draw::regions::Cost>>>,
    pub globals: Env,
    pub initializing_module: bool,
    pub(crate) providers: Option<&'static Providers>,
    pub extension: DomainState<vela_stdlib::binding::State>,
    pub cache_stats: Json,
    pub audio: DomainState<super::providers::Audio>,
}
impl Drop for Execution {
    fn drop(&mut self) {
        self.globals.release()
    }
}
impl Execution {
    pub fn new(options: Options) -> Self {
        Self::with_providers(options, Providers::DEFAULT)
    }

    /// Use the same compiler, linker and VM without installing media implementations.
    pub fn script(options: Options) -> Self {
        Self::with_providers(options, None)
    }

    pub(crate) fn with_providers(options: Options, providers: Option<&'static Providers>) -> Self {
        let globals = Env::new(None);
        builtins::globals(&globals);
        globals.define("time", Value::Num(0.), false);
        globals.define("viewport", Value::Undefined, false);
        globals.define("state", Value::Undefined, false);
        globals.define("sampleRate", Value::Num(options.sample_rate as f64), false);
        Self {
            external: Default::default(),
            logical: None,
            collecting: None,
            budget: Budget {
                limits: options.limits.clone(),
                ..Default::default()
            },
            document: Default::default(),
            host: Default::default(),
            trace: Default::default(),
            random: RandomStream {
                seed: options.seed,
                active_seed: options.seed,
                ..Default::default()
            },
            duration: None,
            library_input: Value::Undefined,
            observation: Default::default(),
            verification: Default::default(),
            numeric_engine: Default::default(),
            cache: Default::default(),
            via: vec![None],
            source_bytes: 0,
            module_depth: 0,
            version: frontend::VERSION.into(),
            render_stats: Default::default(),
            render_timings: Default::default(),
            options,
            globals,
            call_files: vec![],
            stack: vec![],
            file: 0,
            sources: vec![],
            binding: Default::default(),
            target: Target::Ready,
            #[cfg(feature = "scene")]
            region_slots: Vec::new(),
            #[cfg(feature = "scene")]
            region_skip: None,
            initializing_module: false,
            providers,
            extension: Default::default(),
            cache_stats: json!({}),
            audio: Default::default(),
        }
    }
    pub fn reset_random(&mut self, seed: u64) {
        self.random.seed.get_or_insert(seed);
        self.random.active_seed = Some(seed);
        self.random.random_position = 0;
    }
    pub fn random(&mut self) -> f64 {
        // Defer entropy until a draw so an explicit seed (including zero) wins.
        if self.random.seed.is_none() {
            let seed = *self.random.fallback.get_or_init(|| {
                use std::hash::{BuildHasher, Hasher};
                std::collections::hash_map::RandomState::new()
                    .build_hasher()
                    .finish()
                    & ((1 << 53) - 1)
            });
            self.reset_random(seed);
        }
        self.random.random_calls += 1;
        self.random.random_position += 1;
        crate::math::random(
            self.random
                .active_seed
                .unwrap()
                .wrapping_add(self.observation.stream),
            self.random.random_position,
        )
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
            self.random.random_position = 0;
            self.random.active_seed = self.random.seed;
        }
        Ok(())
    }
    pub fn computed(&mut self, kind: &str, at: usize) -> Result<()> {
        if self.trace.scope_ids.is_empty() {
            self.event("computed", kind, at);
        }
        Ok(())
    }
    pub fn event(&mut self, kind: &str, name: &str, at: usize) {
        if kind == "node" && self.capturing() {
            return;
        }
        if self.options.steps {
            let mut e = json!({"pending":self.document.pending,"kind":kind,"name":name,"offset":at,"steps":self.budget.steps,"calls":self.stack,"active_seed":self.random.active_seed,"random_position":self.random.random_position,"runtime_checked":false});
            if let Some(s) = self.sources.get(self.file) {
                e.as_object_mut()
                    .unwrap()
                    .extend(s.position(at).as_object().unwrap().clone())
            }
            if let Some(audio) = self.audio.current() {
                audio.trace(kind, &mut e);
            }
            if self.options.snapshots || self.trace.on_event.is_some() {
                if self.options.snapshots && matches!(kind, "node" | "document") {
                    let bytes = stacker::maybe_grow(4 << 20, 8 << 20, || {
                        let mut nodes = self.document.nodes.clone();
                        for (mut parent, mut siblings) in self
                            .document
                            .parents
                            .iter()
                            .cloned()
                            .zip(self.document.preceding.iter().cloned())
                            .rev()
                        {
                            parent.children = nodes;
                            siblings.push(parent);
                            nodes = siblings;
                        }
                        serialize(&nodes).into_bytes()
                    });
                    self.trace.snapshots.push((self.trace.events.len(), bytes));
                }
                if let Some(callback) = self.trace.on_event.as_mut() {
                    let mut event = e.clone();
                    event["nodes"] = svg::flat_open(
                        &self.document.parents,
                        &self.document.preceding,
                        &self.document.nodes,
                    );
                    if let Err(error) = callback(&event) {
                        self.budget.callback_error = Some(error);
                    }
                }
            }
            self.trace.events.push(e)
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
        // A dynamic lookup can obscure an external callee during staging.
        // Host effects cannot be rolled back or skipped on a block hit.
        if self.audio.current().is_some_and(|a| a.sampling) && vela_stdlib::binding::external(name)
        {
            return Err(Error::new(
                at,
                "E_STAGE_EFFECT",
                "Read resources before sampling. Capture the result in the waveform",
            ));
        }
        // Keep the same argument and resource-policy errors without installing a decoder.
        if self.providers.is_none() && name == "read" {
            self.resource_path(&args, at, "audio", "E_AUDIO_PATH", "E_AUDIO_DISABLED")?;
        }
        match name {
            "getCTM" | "getLocalMatrix" if !self.extension_active() => {
                self.transform_query(name, args, at)
            }
            "image.read" => self.read_image(args, at),
            _ => (self.provider(at)?.invoke)(self, name, args, receiver, at),
        }
    }
}
