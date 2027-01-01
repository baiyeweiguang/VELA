//! Per-binding specialization, resource snapshots and observation ports.
use crate::program::stage::{self, Deps};
#[cfg(feature = "scene")]
use crate::{ir, runtime::draw, Options};
use std::{collections::BTreeMap, sync::Arc};
use vela_stdlib::vector::Stats;

#[derive(Clone, Default)]
pub(crate) struct BindingState {
    pub resources: BTreeMap<(usize, String), Arc<crate::interop::Resource>>,
    #[cfg(feature = "scene")]
    pub kernel: Option<Arc<draw::DrawKernel>>,
    #[cfg(feature = "scene")]
    pub regions: Option<Arc<draw::regions::Partition>>,
    pub stats: Stats,
    #[cfg(feature = "scene")]
    pub vector_export: bool,
    pub ports: Option<vela_stdlib::ports::Ports>,
    pub facts: Arc<stage::Analysis>,
    frozen: bool,
    pub(crate) replaying: bool,
}
impl BindingState {
    pub fn deps(&self, file: usize, at: usize) -> Deps {
        self.facts
            .locations
            .get(&(file, at))
            .copied()
            .unwrap_or(Deps::UNKNOWN)
    }
    pub fn bound(&self) -> bool {
        self.frozen
    }
}
#[cfg(feature = "scene")]
pub(crate) fn can_specialize(options: &Options) -> bool {
    let limits = &options.limits;
    let defaults = crate::Limits::default();
    options.numeric
        && !options.observe
        && !options.strict_svg
        && !options.steps
        && limits.nodes >= defaults.nodes
        && limits.steps == usize::MAX
        && limits.allocation >= defaults.allocation
        && limits.depth >= defaults.depth
        && limits.string >= defaults.string
        && limits.output >= defaults.output
        && limits.array >= defaults.array
}
#[cfg(feature = "scene")]
impl BindingState {
    pub fn replay(&mut self) {
        self.replaying = true;
        self.kernel = None;
        self.regions = None;
        self.frozen = true;
    }

    pub fn freeze(&mut self) {
        self.frozen = true;
    }
    pub fn specialize(
        &mut self,
        unit: &ir::Program,
        options: &Options,
        graph: &crate::modules::Graph,
    ) {
        if self.frozen {
            return;
        }
        let old = self.kernel.take();
        self.regions = None;
        let limits = &options.limits;
        if !self.facts.externs.is_empty() || !can_specialize(options) {
            return;
        }
        self.kernel = draw::specialize(unit, Some(graph), old.as_deref(), &mut self.stats).map(
            |mut kernel| {
                // The root is implicit in the draw kernel and counts as one SVG node.
                kernel.node_limit = limits.nodes.saturating_sub(1);
                Arc::new(kernel)
            },
        );
        if self.kernel.is_none() {
            self.regions =
                draw::regions::partition(unit, Some(graph), self, limits.nodes.saturating_sub(1))
                    .map(Arc::new);
        }
    }
}
