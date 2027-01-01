//! Numeric scenes and typed observations emitted by the VELA compiler.
pub(crate) mod columns;
mod diagnostic;
mod regions;
use crate::runtime::binding_state::BindingState;
mod ir;
pub(crate) mod lower;
mod object;
pub mod output;
#[cfg(test)]
mod tests;
pub mod timeline;
mod tracks;
mod validate;
pub(crate) use crate::svg::viewport;

use crate::runtime::draw::regions::{has_headroom, Cost, Partition, Slot};
use crate::{raster, runtime::draw::DrawCache, Execution, Options};
pub use diagnostic::{seconds, source_error};
pub use ir::*;
use std::sync::{Arc, OnceLock};

#[cfg(test)]
use crate::session::Files;
pub(crate) use diagnostic::module_diagnostic;
pub(crate) type View = (Option<[u32; 2]>, [u32; 4]);
pub(crate) struct Pose {
    pub scene: Scene,
    pub svg: Option<Arc<[u8]>>,
}
/// A checked SVG snapshot never stands in for a numeric pose.
pub(crate) enum Projection<T> {
    Snapshot(Arc<[u8]>),
    Full(T),
}
/// One immutable binding for both retained fragments and computed blocks.
/// Fully numeric programs have no retained root. A mixed binding keeps the
/// template's ordered slots next to the kernels that populate them.
pub(crate) struct Instance {
    pub(crate) template: Option<lower::Template>,
    pub(crate) retime: Option<Box<lower::retime::Plan>>,
    at: Time,
    options: Options,
    program: crate::Program,
    binding: BindingState,
    fragments: Option<crate::cache::Fragments>,
    external: crate::callback::Tape,
    slots: Vec<Slot>,
    refinement: OnceLock<Box<Instance>>,
}

impl Instance {
    fn sample(
        &self,
        at: Time,
        viewport: Option<[u32; 2]>,
        cancel: &CancelToken,
        stats: &mut Stats,
    ) -> Result<Pose> {
        self.evaluate(at, viewport, cancel, stats, None)?
            .retained()
            .pose(at, cancel)
    }
    fn evaluate(
        &self,
        at: Time,
        viewport: Option<[u32; 2]>,
        cancel: &CancelToken,
        stats: &mut Stats,
        regions: Option<(Arc<Partition>, Vec<Option<Cost>>)>,
    ) -> Result<Instance> {
        self.replay(
            at,
            viewport,
            cancel,
            stats,
            regions,
            Execution::emit_instance,
        )
    }

    fn replay<T>(
        &self,
        at: Time,
        viewport: Option<[u32; 2]>,
        cancel: &CancelToken,
        stats: &mut Stats,
        regions: Option<(Arc<Partition>, Vec<Option<Cost>>)>,
        emit: impl Fn(&mut Execution, &crate::Program, Time) -> crate::Result<T> + Copy,
    ) -> Result<T> {
        let mut vm = Execution::new(self.options.clone());
        if let Some(viewport) = viewport {
            vm.options.inputs.viewport = Some(viewport);
        }
        vm.external.tape = self.external.reader();
        vm.binding = self.binding.clone();
        vm.binding.stats = Stats::default();
        vm.cache.fragments = self.fragments.clone();
        vm.binding.replay();
        if let Some((regions, costs)) = regions {
            vm.binding.regions = Some(regions);
            vm.region_skip = (!costs.is_empty()).then_some(costs);
        }
        // The work's audio is mixed once, when its schedule is bound.
        vm.options.svg_only = true;
        let token = cancel.clone();
        vm.budget.cancel = Some(Box::new(move || Ok(token.is_cancelled())));
        let plan = vm
            .run_with(crate::Target::Scene, at, &self.program, emit)
            .map_err(|e| module_diagnostic(&vm, e))?;
        vm.external
            .tape
            .finish()
            .map_err(|e| module_diagnostic(&vm, e))?;
        for (k, n) in &vm.binding.stats.0 {
            stats.add(k, *n);
        }
        stats.add("static_fragment_hits", vm.cache.replayed as u64);
        if vm.region_skip.is_some() && !Slot::has_headroom(&vm) {
            // Replay the exact formatting costs when close to a limit.
            return self.replay(at, viewport, cancel, stats, None, emit);
        }
        Ok(plan)
    }

    // Only a failed, side-effect-free transform guard may fall through to replay.
    fn retimed(&self, at: Time, cancel: &CancelToken, stats: &mut Stats) -> Result<Option<Pose>> {
        let Some(plan) = &self.retime else {
            return Ok(None);
        };
        let pose = plan.sample(self, at, cancel, stats);
        cancel.check()?;
        Ok(pose)
    }

    pub(crate) fn project_svg(
        &self,
        at: Time,
        cache: &DrawCache,
        cancel: &CancelToken,
        stats: &mut Stats,
    ) -> Result<Projection<Pose>> {
        let at = at.normalized()?;
        let Some(template) = self
            .template
            .as_ref()
            .filter(|t| t.checked.is_some() && at != self.at)
        else {
            return self
                .at(at, cache, cancel, stats, None)
                .map(Projection::Full);
        };
        cancel.check()?;
        if let Some(pose) = self.retimed(at, cancel, stats)? {
            return Ok(Projection::Full(pose));
        }
        let sample = self.replay(at, None, cancel, stats, None, |vm, p, at| {
            // Guard the current document after binding and verification. A
            // miss lowers that very document, without rerunning user code.
            if let Some(svg) = template.snapshot(vm, p.entry()) {
                vm.binding.stats.add("svg_scene_skips", 1);
                return svg
                    .map(Projection::Snapshot)
                    .map_err(|e| source_error(p.source(), e));
            }
            vm.emit_instance(p, at).map(Projection::Full)
        })?;
        match sample {
            Projection::Snapshot(bytes) => Ok(Projection::Snapshot(bytes)),
            Projection::Full(plan) => plan.retained().pose(at, cancel).map(Projection::Full),
        }
    }

    fn retained(&self) -> &lower::Template {
        self.template
            .as_ref()
            .expect("residual blocks always emit a template")
    }
    pub(crate) fn has_folds(&self) -> bool {
        self.binding.kernel.as_ref().is_some_and(|p| p.has_folds())
    }
    pub(crate) fn at(
        &self,
        at: Time,
        cache: &DrawCache,
        cancel: &CancelToken,
        stats: &mut Stats,
        view: Option<View>,
    ) -> Result<Pose> {
        let at = at.normalized()?;
        cancel.check()?;
        if let Some(p) = &self.binding.kernel {
            return match p.instantiate(&self.options.params, at, cache, cancel, stats, view) {
                // e.g. a JS conditional can observe Infinity without ever
                // writing an infinite coordinate. Preserve ordinary semantics.
                Err(e) if regions::guard_failed(&e) => self.deopt(at, cache, cancel, stats, view),
                result => result.map(|mut scene| {
                    if let Some(origin) = p.retained_root {
                        // Preserve the retained SVG root, including its
                        // source origin, across specialization and deopt.
                        scene.nodes = Arc::new([Node {
                            origin,
                            id: None,
                            transform: IDENTITY,
                            opacity: 1.,
                            clip: None,
                            kind: NodeKind::Group(scene.nodes),
                        }])
                        .into();
                    }
                    Pose { scene, svg: None }
                }),
            };
        }
        if !self.slots.is_empty() {
            self.mixed(at, cache, cancel, stats, view)
        } else if at != self.at && self.binding.facts.inputs.time() {
            if let Some(pose) = self.retimed(at, cancel, stats)? {
                return Ok(pose);
            }
            self.sample(at, None, cancel, stats)
        } else {
            self.retained().pose(at, cancel)
        }
    }
}

/// Handle for repeatedly sampling a compiled visual result.
pub struct SceneProgram {
    plan: Instance,
    ports: DrawCache,
    tiles: raster::RenderCache,
}
impl SceneProgram {
    /// Only complete scenes are reusable outside this query. The aligned
    /// cells for a crop must never leak to a vector export or another grid.
    pub fn frame(
        &self,
        at: Time,
        viewport: Option<[u32; 2]>,
        roi: Option<[u32; 4]>,
        stats: &mut Stats,
    ) -> Result<(FrameSpec, Frame)> {
        let cancel = CancelToken::default();
        let scene = if self.plan.binding.facts.inputs.viewport()
            && viewport.is_some()
            && self.plan.options.inputs.viewport != viewport
        {
            self.plan
                .sample(at.normalized()?, viewport, &cancel, stats)?
        } else {
            self.plan
                .at(at, &self.ports, &cancel, stats, roi.map(|r| (viewport, r)))?
        }
        .scene;
        let spec = FrameSpec {
            at,
            viewport_px: viewport.unwrap_or_else(|| scene.size.map(|v| v.ceil() as u32)),
            roi_px: roi,
        };
        let frame = raster::render(&scene, &spec, &self.tiles, &cancel, stats)?;
        Ok((spec, frame))
    }
    pub fn instantiate(&self, at: Time, stats: &mut Stats) -> Result<Scene> {
        self.plan
            .at(at, &self.ports, &CancelToken::default(), stats, None)
            .map(|pose| pose.scene)
    }
    pub fn svg(&self, at: Time, stats: &mut Stats) -> Result<Vec<u8>> {
        match self
            .plan
            .project_svg(at, &self.ports, &CancelToken::default(), stats)?
        {
            Projection::Snapshot(bytes)
            | Projection::Full(Pose {
                svg: Some(bytes), ..
            }) => Ok(bytes.to_vec()),
            Projection::Full(pose) => Ok(output::svg(&pose.scene)?.into_bytes()),
        }
    }
}
impl Execution {
    pub(crate) fn emit_instance(
        &mut self,
        program: &crate::Program,
        at: Time,
    ) -> crate::Result<Instance> {
        let source = program.source();
        if self.has_artifact_claims() && self.options.strict_verification {
            return Err(crate::Error::new(
                0,
                "E_UNSUPPORTED",
                "SVG artifact claims require a vector build. Use check before native preview",
            ));
        }
        let template = if self.binding.kernel.as_ref().is_some_and(|p| {
            !p.has_folds()
                || (!self.binding.vector_export && has_headroom(self, self.budget.node_count))
        }) {
            None
        } else {
            self.binding.kernel = None;
            if !self.binding.bound() && self.reads_time() && self.binding.ports.is_none() {
                self.binding.ports = Some(lower::Ports::new(16_384));
            }
            if self.binding.vector_export || self.region_skip.is_none() && !Slot::has_headroom(self)
            {
                self.region_slots.clear();
            }
            let t = lower::compile(self, program.entry()).map_err(|e| source_error(source, e))?;
            if self.region_skip.is_none()
                && self.region_slots.iter().any(|s| s.insert == usize::MAX)
            {
                self.region_slots.clear();
            }
            Some(t)
        };
        let retime = self
            .document
            .retime
            .take()
            .and_then(|plan| plan.finish(self, program.entry(), template.as_ref()?));
        let mut binding = self.binding.clone();
        binding.stats = Stats::default();
        Ok(Instance {
            at,
            retime,
            template,
            program: program.clone(),
            options: self.options.clone(),
            binding,
            fragments: self.cache.fragments.clone(),
            external: self.external.tape.clone(),
            slots: std::mem::take(&mut self.region_slots),
            refinement: OnceLock::new(),
        })
    }
}
impl From<Instance> for SceneProgram {
    fn from(plan: Instance) -> Self {
        Self {
            plan,
            ports: Default::default(),
            tiles: Default::default(),
        }
    }
}
