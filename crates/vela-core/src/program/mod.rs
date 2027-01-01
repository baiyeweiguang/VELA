//! Compile and link source exactly once. The executable is also the boundary
//! for portable archives, fresh bindings and editor snapshots.
mod archive;
pub(crate) mod externs;
pub use externs::ExternRegistry;
pub(crate) mod instance;
pub mod ir;
pub(crate) mod modules;
mod script;
pub use instance::{Handle, InstanceValue, ProgramInstance};
pub(crate) mod stage;
pub(crate) use crate::frontend::SourceCache;
use crate::ir::StmtKind;
use crate::*;
use std::sync::Arc;
use vela_stdlib::vector::Time;
pub fn source_error(source: &str, e: vela_stdlib::vector::Error) -> crate::Error {
    let at = source.get(..e.origin).unwrap_or("").chars().count();
    crate::Error::new(at, &e.code, e.message)
}

/// Fully linked executable. Only the editor owns parse trees. Each request
/// gets independent bindings and execution state, even across threads.
#[derive(Clone)]
pub struct Program(Arc<Linked>);

struct Linked {
    logical: Option<Arc<()>>,
    // Shared only by replays of this prepared program, never serialized.
    random_seed: Arc<std::sync::OnceLock<u64>>,
    graph: modules::Graph,
    sources: Vec<Source>,
    via: Vec<Option<(usize, usize)>>,
    facts: Arc<stage::Analysis>,
    sites: Arc<HashMap<(usize, usize), u64>>,
    source_bytes: usize,
    entry_chars: usize,
    library: bool,
}
impl Program {
    /// True for an entry with declarations only, including a script with main.
    pub fn is_library(&self) -> bool {
        self.0.library
    }
    pub fn source(&self) -> &str {
        &self.0.sources[0].text
    }
    pub(crate) fn graph(&self) -> &modules::Graph {
        &self.0.graph
    }
    pub(crate) fn entry(&self) -> &ir::Program {
        &self.graph().units[0].program
    }
    pub(crate) fn sources(&self) -> &[Source] {
        &self.0.sources
    }
    #[cfg(feature = "scene")]
    pub(crate) fn specialize(&self, vm: &mut Execution) {
        vm.binding.facts = self.0.facts.clone();
        vm.binding
            .specialize(self.entry(), &vm.options, self.graph());
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    Ready,
    Document,
    Archive,
    Script,
    Export,
    Audio,
    Scene,
}

/// Select the result of one compilation. The compiler owns all targets,
/// including the validation boundary before a host encodes media.
pub struct Output<T> {
    target: Target,
    at: Time,
    emit: fn(&mut Execution, &Program, Time) -> Result<T>,
}

impl Output<Vec<u8>> {
    pub const SVG: Self = Self {
        target: Target::Document,
        at: Time(0, 1),
        emit: |vm, program, _| vm.emit_svg(program),
    };
    pub const AUDIO: Self = Self {
        target: Target::Audio,
        emit: |vm, _, _| {
            (vm.provider(0)?.mix)(vm)?;
            vm.verify_process()?;
            Ok(vec![])
        },
        ..Self::EXPORT
    };
    pub const EXPORT: Self = Self {
        target: Target::Export,
        ..Self::SVG
    };
}
#[cfg(feature = "scene")]
impl Output<scene::Instance> {
    pub(crate) fn bound(at: Time) -> Self {
        Self {
            target: Target::Scene,
            at,
            emit: Execution::emit_instance,
        }
    }
}
#[cfg(feature = "scene")]
impl Output<scene::SceneProgram> {
    /// Request an editable vector projection of the same sampled scene.
    pub fn preserve_svg(mut self) -> Self {
        self.emit = |vm, src, at| {
            vm.binding.vector_export = true;
            vm.emit_instance(src, at).map(Into::into)
        };
        self
    }
    pub fn scene(at: Time) -> Self {
        Self {
            target: Target::Scene,
            at,
            emit: |vm, src, at| vm.emit_instance(src, at).map(Into::into),
        }
    }
}

impl Execution {
    /// Convenience for a single observation. No execution path calls the parser.
    pub fn compile<T>(&mut self, output: Output<T>, source: &str) -> Result<T> {
        let program = self.prepare(source)?;
        self.run_program(output, &program)
    }

    pub fn prepare(&mut self, source: &str) -> Result<Program> {
        self.prepare_revision(source.into(), &mut SourceCache::default())
    }

    pub(crate) fn prepare_revision(
        &mut self,
        text: Arc<str>,
        cache: &mut SourceCache,
    ) -> Result<Program> {
        let chars = self.start_source(text)?;
        let program = cache.lower(&self.sources[0], &mut self.binding.stats)?;
        self.resolve_program(program, chars, modules::Inputs::Source(cache))
    }

    fn start_source(&mut self, text: Arc<str>) -> Result<usize> {
        self.begin_entry()?;
        self.source_bytes = text.len();
        if text.len() > self.budget.limits.source_bytes {
            return Err(self.budget.exceeded(0, "source_bytes", text.len()));
        }
        let chars = text.chars().count();
        self.sources
            .push(Source::shared(self.options.filename.clone(), text));
        self.budget.charge(0, 0, 4 * chars)?;
        Ok(chars)
    }

    fn resolve_program(
        &mut self,
        program: ir::Program,
        chars: usize,
        inputs: modules::Inputs<'_>,
    ) -> Result<Program> {
        let library = self.contracts(&program)?;
        let graph = self.link_project(program, inputs).map_err(|mut e| {
            e.file.get_or_insert(self.file);
            e
        })?;
        self.binding.stats.add("program_links", 1);
        self.linked(graph, chars, library)
    }

    fn linked(
        &mut self,
        graph: modules::Graph,
        entry_chars: usize,
        library: bool,
    ) -> Result<Program> {
        let mut facts = stage::analyze(&graph, &self.globals)?;
        facts.externs.sort_by_key(|d| (d.file, d.at));
        // Capture defining paths before a different host attaches the program.
        if !facts.externs.is_empty() {
            facts.module_names = (0..graph.units.len())
                .map(|file| self.archive_name(&graph, file))
                .collect::<Result<_>>()?;
        }
        let facts = Arc::new(facts);
        if self.options.limits.steps == usize::MAX {
            if let Some(error) = &facts.metered_loop {
                return Err(error.clone());
            }
        }
        if facts.inputs.dynamic() && facts.random {
            for (i, m) in graph.units.iter().enumerate() {
                self.register_sites(i, &m.program);
            }
        }
        self.module_depth = graph.units[0].depth - 1;
        let linked = Program(Arc::new(Linked {
            logical: (facts.inspection || crate::runtime::logical::uses(&graph))
                .then(|| Arc::new(())),
            random_seed: Default::default(),
            graph,
            entry_chars,
            library,
            facts,
            sources: self.sources.clone(),
            via: self.via.clone(),
            sites: self.observation.rng_sites.clone(),
            source_bytes: self.source_bytes,
        }));
        // Unit linking always validates signatures. Scripts also need this
        // check on direct builds and archive load, before main can execute.
        if linked.graph().relative_names || (library && linked.entry().script_entry().is_ok()) {
            archive::validate_imports(&linked)?;
        }
        Ok(linked)
    }

    fn begin_entry(&mut self) -> Result<()> {
        if self.target != Target::Ready || !self.sources.is_empty() {
            return Err(Error::new(
                0,
                "E_TYPE",
                "Create a fresh execution for each binding",
            ));
        }
        if let Some(root) = &mut self.options.module_root {
            *root = root
                .canonicalize()
                .map_err(|_| Error::new(0, "E_IMPORT_PATH", "Invalid project directory"))?;
        }

        if !matches!(self.options.svg_target.as_str(), "portable" | "chromium")
            || self.options.svg_target == "chromium"
                && (!self.options.optimize_2d || self.options.optimization != 2)
            || self.options.seed.is_some_and(|s| s >= 1 << 53)
            || !self.options.valid_media()
            || self.options.optimization > 2
            || self.options.optimize_2d && self.options.optimization == 0
        {
            return Err(Error::new(0, "E_TYPE", "Invalid compiler options"));
        }
        if self.options.steps {
            self.options.svg_only = false
        }
        Ok(())
    }

    fn contracts(&mut self, program: &ir::Program) -> Result<bool> {
        self.prepare_contracts(program)?;
        self.version.clone_from(&program.version);
        self.document.opaque = matches!(
            program.block.code.first().map(|s| &s.kind),
            Some(StmtKind::Raw(_))
        );
        if self.document.opaque && self.options.strict_svg {
            return Err(Error::new(
                0,
                "E_SVG_VALUE",
                "Structured SVG validation is unavailable for whole-document raw-svg!",
            ));
        }
        let library =
            !program.exports.is_empty() && program.block.code.iter().all(modules::declaration);
        if library && !self.verification.library_compatible() {
            return Err(Error::new(
                0,
                "E_MODULE",
                "Libraries may declare only verify! ideal contracts",
            ));
        }
        Ok(library)
    }

    /// Bind a previously linked program. No module resolution, source scans or
    /// lexical analysis occur here. Reapply logical charges in original order.
    fn attach(&mut self, graph: &modules::Graph, entry_chars: usize) -> Result<bool> {
        self.options.filename.clone_from(&self.sources[0].name);
        self.module_depth = graph.units[0].depth - 1;
        if self.source_bytes > self.budget.limits.source_bytes {
            return Err(self.budget.exceeded(0, "source_bytes", self.source_bytes));
        }
        if self.sources.len() - 1 > self.budget.limits.modules {
            return Err(self.budget.exceeded(0, "modules", self.sources.len() - 1));
        }
        if self.module_depth > self.budget.limits.module_depth {
            return Err(self.budget.exceeded(0, "module_depth", self.module_depth));
        }
        self.budget.charge(0, 0, 4 * entry_chars)?;
        let library = self.contracts(&graph.units[0].program)?;
        for &(file, at, steps, size) in &graph.charges {
            self.file = file;
            self.budget.charge(at, steps, size)?;
        }
        self.file = 0;
        for (i, unit) in graph.units.iter().enumerate().skip(1) {
            self.install_annotations(i, &unit.program);
        }
        Ok(library)
    }

    /// Observe an immutable program on a fresh execution instance.
    pub fn run_program<T>(&mut self, output: Output<T>, program: &Program) -> Result<T> {
        self.run_with(output.target, output.at, program, output.emit)
    }

    pub(crate) fn run_with<T>(
        &mut self,
        target: Target,
        at: Time,
        program: &Program,
        emit: impl FnOnce(&mut Self, &Program, Time) -> Result<T>,
    ) -> Result<T> {
        self.with_program(target, program, |vm| {
            if matches!(vm.target, Target::Export | Target::Audio) {
                vm.defer_delivery_checks();
            }
            let at = at
                .normalized()
                .map_err(|e| source_error(program.source(), e))?;
            vm.globals.define("time", Value::Num(at.seconds()), false);
            vm.bind_program(program)?;
            emit(vm, program, at)
        })
    }

    fn with_program<T>(
        &mut self,
        target: Target,
        program: &Program,
        run: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        self.start_program(target, program)?;
        let result = run(self);
        #[cfg(feature = "media")]
        if let Some(audio) = self.audio.current_mut() {
            audio.release_working_set();
        }
        self.numeric_engine.release_working_set();
        self.globals.release();
        if let Some(error) = self.budget.callback_error.take() {
            return Err(error);
        }
        result.map_err(|mut e| {
            e.file.get_or_insert(self.file);
            e
        })
    }

    fn start_program(&mut self, target: Target, program: &Program) -> Result<()> {
        if self.target != Target::Ready {
            return Err(Error::new(
                0,
                "E_TYPE",
                "Create a fresh execution for each binding",
            ));
        }
        self.logical = program
            .0
            .logical
            .clone()
            .map(crate::runtime::logical::Table::new);
        let fresh = self.sources.is_empty();
        if fresh {
            self.begin_entry()?;
        }
        self.target = target;
        if fresh {
            let p = &program.0;
            self.sources.clone_from(&p.sources);
            self.via.clone_from(&p.via);
            self.source_bytes = p.source_bytes;
            self.attach(&p.graph, p.entry_chars)?;
        } else if !Arc::ptr_eq(&program.0.sources[0].text, &self.sources[0].text) {
            return Err(Error::new(
                0,
                "E_TYPE",
                "Execution already owns a different program",
            ));
        }
        self.random.fallback = program.0.random_seed.clone();
        self.binding.facts = program.0.facts.clone();
        self.observation.rng_sites = program.0.sites.clone();
        if target != Target::Archive {
            self.resolve_externs()?;
        }
        Ok(())
    }

    fn bind_program(&mut self, executable: &Program) -> Result<()> {
        let p = &executable.0;
        // A linked program may be rebound on a different host.
        if self.budget.limits.steps == usize::MAX {
            if let Some(error) = &p.facts.metered_loop {
                return Err(error.clone());
            }
        }
        let graph = &p.graph;
        let program = executable.entry();
        let library = p.library;
        let end = p.entry_chars;
        if matches!(self.target, Target::Scene | Target::Archive) && self.options.baseline.is_some()
        {
            return Err(Error::new(
                0,
                "E_UNSUPPORTED",
                "Native observations cannot use SVG baselines",
            ));
        }
        self.file = 0;
        if self.target == Target::Archive {
            return Ok(());
        }
        #[cfg(feature = "scene")]
        if self.target == Target::Scene {
            executable.specialize(self);
        }
        self.bind_inputs(program)?;
        if let Some(provider) = self.providers {
            (provider.bound)(self, program);
        }
        #[cfg(feature = "scene")]
        if self.target == Target::Scene {
            // A recurrence still needs the initial VM pass for budgets and diagnostics.
            if self.binding.kernel.as_ref().is_some_and(|p| !p.has_folds()) {
                self.numeric_duration(program)?;
                return Ok(());
            }
            if self.reads_time() && !self.options.steps && !self.binding.facts.audio_time {
                self.cache.fragments.get_or_insert_with(Default::default);
                self.document.retime = scene::lower::retime::Plan::start(self, executable);
            }
        }
        self.run_project(graph, library)?;
        if matches!(self.target, Target::Document | Target::Export) && self.reads_time() {
            self.document.vector_missing = true;
        }
        if library {
            if self.options.check {
                self.verify_build(None)?;
                return Ok(());
            }
            return Err(Error::new(
                0,
                "E_MODULE",
                "Library files have no canvas. Compile the entry file that imports this library",
            ));
        }
        if !self.document.opaque && !self.document.nodes.iter().any(Node::is_element) {
            return Err(Error::new(end, "E_XML", "Missing svg root element"));
        }
        self.references()?;
        self.count_expansions();
        if self.target == Target::Scene {
            if !self.options.svg_only {
                if let Some(p) = self.providers {
                    (p.mix)(self)?;
                }
            }
            self.verify_process()?;
        }
        Ok(())
    }
    pub fn reads_time(&self) -> bool {
        self.binding.facts.inputs.time()
    }
    pub fn timing(&self) -> Json {
        if let Some(duration) = self.duration {
            json!({"kind":"finite","end":duration,"declared":true})
        } else if self.reads_time()
            && (!matches!(self.target, Target::Document | Target::Export)
                || self.document.vector_missing)
        {
            json!({"kind":"indefinite","end":null})
        } else {
            media::timing(&self.document.nodes)
        }
    }
    fn emit_svg(&mut self, program: &Program) -> Result<Vec<u8>> {
        let end = program.0.entry_chars;
        if self.options.check && self.document.nodes.is_empty() {
            return Ok(vec![]);
        }
        if self.reads_time() {
            match vector::install(program, self) {
                Ok(()) => self.document.vector_missing = false,
                Err(e)
                    if e.code == "E_EXPORT_UNSUPPORTED"
                        && self.options.check
                        && self.options.baseline.is_none() => {}
                Err(e) => return Err(e),
            }
        }
        svg::optimize::finish(self)?;
        let text = serialize(&self.document.nodes);
        let output = if self.document.opaque {
            svg::validation::encode_xml(
                text,
                self.document.nodes.first().map_or(0, |node| node.at),
            )?
        } else {
            text.into_bytes()
        };
        if output.len() > self.budget.limits.output {
            return Err(self.budget.exceeded(end, "output", output.len()));
        }
        if !self.options.svg_only {
            if let Some(p) = self.providers {
                (p.mix)(self)?;
            }
        }
        self.verify_build((!self.document.vector_missing).then_some(output.as_slice()))?;
        self.event("document", "", end);
        Ok(output)
    }
}

#[cfg(test)]
mod r1;
