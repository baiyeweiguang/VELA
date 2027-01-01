//! Immutable project inputs. Resident requests and one-shot builds bind
//! parameters through the same compiler and share the same Scene IR.
use super::Files;
use crate::{
    runtime::binding_state::BindingState,
    scene::{module_diagnostic, Bindings, CancelToken, FrameSpec, Instance, Result, Stats, Time},
    Execution, Options,
};
use std::sync::Arc;

pub(crate) struct Project {
    settings: Arc<Options>,
    entry: String,
    binding: BindingState,
    cache: crate::program::SourceCache,
    program: crate::Program,
}

fn options(entry: &str, settings: &Options) -> Options {
    Options {
        filename: entry.into(),
        modules_enabled: true,
        svg_only: true,
        modules: Default::default(),
        ..settings.clone()
    }
}
impl Project {
    pub fn prepare(
        entry: &str,
        files: &Files,
        previous: Option<&Self>,
        stats: &mut Stats,
        settings: Arc<Options>,
        edits: Vec<crate::ir::pages::Edit>,
        pool: std::sync::Weak<super::Pool>,
    ) -> Result<Self> {
        let mut vm = Execution::new(options(entry, &settings));

        let mut cache = previous.map(|p| p.cache.clone()).unwrap_or_default();
        cache.edits = edits;
        cache.pool = pool;
        cache.editable = true;
        cache.files = files.clone();
        let program = vm
            .prepare_revision(files[entry].clone(), &mut cache)
            .map_err(|e| module_diagnostic(&vm, e))?;
        cache.retain_used(program.sources());
        vm.binding.kernel = previous.and_then(|prev| prev.binding.kernel.clone());
        program.specialize(&mut vm);
        let mut binding = std::mem::take(&mut vm.binding);
        binding.freeze();
        for (k, n) in &binding.stats.0 {
            stats.add(k, *n);
        }
        Ok(Self {
            entry: entry.into(),
            binding,
            cache,
            program,
            settings,
        })
    }

    pub fn dependencies(&self) -> impl Iterator<Item = &str> {
        self.program
            .sources()
            .iter()
            .skip(1)
            .map(|s| s.name.as_str())
    }
    pub fn observation(
        &self,
        mut inputs: crate::Inputs,
        view: Option<&FrameSpec>,
    ) -> crate::Inputs {
        let defaults = &self.settings.inputs;
        let deps = self.binding.facts.inputs;
        if deps.state() {
            let state = inputs
                .state
                .get_or_insert_with(|| defaults.state.clone().unwrap_or_default());
            if let Some(keys) = &self.binding.facts.keys {
                state.retain(|k, _| keys.contains(k));
            }
        } else {
            inputs.state = None;
        }
        inputs.viewport = if deps.viewport() {
            view.map(|v| v.viewport_px)
                .or(inputs.viewport)
                .or(defaults.viewport)
        } else {
            None
        };
        inputs.inherit(defaults);
        inputs
    }
    pub fn uses_time(&self) -> bool {
        self.binding.kernel.as_ref().is_none_or(|p| p.uses_time())
    }
    pub fn may_prune(&self, b: &Bindings) -> bool {
        self.binding.kernel.as_ref().is_some_and(|p| p.may_prune(b))
    }

    fn machine(&self, b: &Bindings, inputs: crate::Inputs, cancel: &CancelToken) -> Execution {
        let mut opts = options(&self.entry, &self.settings);
        opts.params.extend(b.clone());
        opts.inputs = inputs;
        let mut vm = Execution::new(opts);
        vm.binding = self.binding.clone();
        vm.binding.stats = Stats::default();
        let token = cancel.clone();
        vm.budget.cancel = Some(Box::new(move || Ok(token.is_cancelled())));
        vm
    }

    pub fn wav(
        &self,
        b: &Bindings,
        inputs: crate::Inputs,
        range: (Time, Time),
        blocks: Option<crate::audio::AudioBlocks>,
        cancel: &CancelToken,
        stats: &mut Stats,
    ) -> Result<Arc<[u8]>> {
        let mut vm = self.machine(b, inputs, cancel);
        vm.options.svg_only = false;
        vm.binding.replay();
        let result = vm.window_wav(&self.program, range.0, range.1, blocks);
        cancel.check()?;
        let bytes = result.map_err(|e| module_diagnostic(&vm, e))?;
        stats.add("audio_sampled_frames", vm.audio.sampled_frames as u64);
        stats.add("audio_reused_frames", vm.audio.reused_frames as u64);
        Ok(bytes.into())
    }

    pub fn bind(
        &self,
        b: &Bindings,
        inputs: crate::Inputs,
        at: Time,
        cancel: &CancelToken,
        ports: Option<crate::scene::lower::Ports>,
        vector_export: bool,
        stats: &mut Stats,
    ) -> Result<(Arc<Instance>, usize)> {
        let mut vm = self.machine(b, inputs, cancel);
        vm.binding.ports = ports;
        vm.binding.vector_export = vector_export;
        let plan = vm.run_program(crate::Output::bound(at), &self.program);
        cancel.check()?;
        let plan = Arc::new(plan.map_err(|e| module_diagnostic(&vm, e))?);
        for (k, n) in &vm.binding.stats.0 {
            stats.add(k, *n);
        }
        // Charge every binding even where the binding shares storage.
        let retained = match &plan.template {
            Some(template) => super::query::Frozen::new(template.scene.clone(), 0)
                .bytes
                .saturating_add(template.svg.as_ref().map_or(0, |s| s.len()))
                .saturating_add(template.checked.as_ref().map_or(0, |v| v.bytes())),
            _ => 0,
        };
        let history = vm.cache.fragments.as_ref().map_or(0, |f| f.reservation());
        // Scratch scopes are transient. Keep their full debit in the VM
        // budget without treating every iteration as a resident frame.
        let live = if plan.has_folds() {
            vm.budget
                .allocated
                .saturating_sub(vm.budget.loop_scratch_charged)
        } else {
            vm.budget.allocated
        };
        let bytes = self
            .program
            .sources()
            .iter()
            .fold(live, |sum, src| sum.saturating_add(src.text.len()))
            .saturating_add(size_of::<Instance>())
            .saturating_add(plan.retime.as_ref().map_or(0, |p| p.bytes()))
            .saturating_add(retained)
            .saturating_add(history);
        Ok((plan, bytes))
    }
}
