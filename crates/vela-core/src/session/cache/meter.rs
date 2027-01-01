//! Replay the work that a fresh execution would have charged. If the
//! remaining budget is too small, run normally so the diagnostic still
//! identifies the exact statement that first exceeded the limit.
use super::*;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Copy, Clone, PartialEq)]
struct Stream {
    seed: Option<u64>,
    active: Option<u64>,
    position: u64,
}
impl Stream {
    fn current(vm: &Execution) -> Self {
        Self {
            seed: vm.random.seed,
            active: vm.random.active_seed,
            position: vm.random.random_position,
        }
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub(crate) struct Cost {
    steps: usize,
    allocation: usize,
    output: usize,
    render: vela_stdlib::binding::Counters,
    pub(crate) nodes: usize,
    serials: usize,
    frames: usize,
    optimized: usize,
    stats: IndexMap<String, usize>,
    calls: u64,
    stream: Option<Stream>,
    end: Option<Stream>,
}

impl Cost {
    pub fn decode(vm: &Execution, data: &Json) -> Option<Self> {
        let cost: Self = serde_json::from_value(data.clone()).ok()?;
        cost.checked(vm)?;
        Some(cost)
    }
    /// Validate the same resource and effect guards for memory and disk hits.
    pub(crate) fn checked(&self, vm: &Execution) -> Option<()> {
        let cost = self;
        if cost
            .stream
            .is_some_and(|stream| stream != Stream::current(vm))
            || cost.stream.is_some() != cost.end.is_some()
            || cost
                .end
                .is_some_and(|s| s.seed.is_some() && s.active.is_none())
            || cost.steps.checked_add(vm.budget.steps)? > vm.budget.limits.steps
            || cost.allocation.checked_add(vm.budget.allocated)? > vm.budget.limits.allocation
            || cost.output.checked_add(vm.budget.output_bytes)? > vm.budget.limits.output
            || cost.nodes.checked_add(vm.budget.node_count)? > vm.budget.limits.nodes
            || cost.serials > vm.budget.limits.nodes
            || cost.frames > vm.budget.limits.steps
        {
            return None;
        }
        cost.calls.checked_add(vm.random.random_calls)?;
        cost.optimized.checked_add(vm.audio.optimized_events)?;
        cost.serials.checked_add(vm.extension.serial)?;
        cost.frames.checked_add(vm.trace.next_id)?;
        for (k, v) in &cost.stats {
            v.checked_add(vm.document.svg_stats.get(k).copied().unwrap_or(0))?;
        }
        Some(())
    }
    pub fn apply(self, vm: &mut Execution) {
        vm.budget.steps += self.steps;
        vm.budget.allocated += self.allocation;
        vm.budget.output_bytes += self.output;
        vm.render_stats += self.render;
        vm.budget.node_count += self.nodes;
        vm.extension.serial += self.serials;
        vm.trace.next_id += self.frames;
        vm.audio.optimized_events += self.optimized;
        vm.random.random_calls += self.calls;
        if let Some(end) = self.end {
            vm.random.seed = end.seed;
            vm.random.active_seed = end.active;
            vm.random.random_position = end.position;
        }
        for (k, v) in self.stats {
            *vm.document.svg_stats.entry(k).or_default() += v;
        }
    }
}

pub(crate) struct Meter {
    steps: usize,
    allocation: usize,
    output: usize,
    render: vela_stdlib::binding::Counters,
    nodes: usize,
    serials: usize,
    pub first_id: usize,
    optimized: usize,
    pub first_node: usize,
    stats: IndexMap<String, usize>,
    calls: u64,
    stream: Stream,
    effects: [usize; 3],
}
fn effects(vm: &Execution) -> [usize; 3] {
    [
        vm.audio.events.len(),
        vm.trace.warnings.len(),
        vm.host.image_resources.len() + vm.host.audio_resources.len(),
    ]
}
impl Meter {
    pub fn start(vm: &Execution) -> Self {
        Self {
            steps: vm.budget.steps,
            allocation: vm.budget.allocated,
            output: vm.budget.output_bytes,
            render: vm.render_stats,
            nodes: vm.budget.node_count,
            serials: vm.extension.serial,
            first_id: vm.trace.next_id,
            optimized: vm.audio.optimized_events,
            first_node: vm.document.nodes.len(),
            stats: vm.document.svg_stats.clone(),
            calls: vm.random.random_calls,
            stream: Stream::current(vm),
            effects: effects(vm),
        }
    }
    pub fn finish(&self, vm: &Execution) -> Option<Json> {
        serde_json::to_value(self.cost(vm)?).ok()
    }
    pub(crate) fn cost(&self, vm: &Execution) -> Option<Cost> {
        if effects(vm) != self.effects {
            return None;
        }
        let calls = vm.random.random_calls.checked_sub(self.calls)?;
        let end = Stream::current(vm);
        let changed = end != self.stream || calls != 0;
        if changed && self.stream.seed.is_none() && calls != 0 {
            return None;
        }
        let mut stats = IndexMap::new();
        for (k, v) in &vm.document.svg_stats {
            if self.stats.get(k) != Some(v) {
                stats.insert(
                    k.clone(),
                    v.checked_sub(self.stats.get(k).copied().unwrap_or(0))?,
                );
            }
        }
        Some(Cost {
            steps: vm.budget.steps.checked_sub(self.steps)?,
            allocation: vm.budget.allocated.checked_sub(self.allocation)?,
            output: vm.budget.output_bytes.checked_sub(self.output)?,
            render: vm.render_stats - self.render,
            nodes: vm.budget.node_count.checked_sub(self.nodes)?,
            serials: vm.extension.serial.checked_sub(self.serials)?,
            frames: vm.trace.next_id.checked_sub(self.first_id)?,
            optimized: vm.audio.optimized_events.checked_sub(self.optimized)?,
            stats,
            calls,
            stream: changed.then_some(self.stream),
            end: changed.then_some(end),
        })
    }
}
