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
    fn current(vm: &Vm) -> Self {
        Self {
            seed: vm.seed,
            active: vm.active_seed,
            position: vm.random_position,
        }
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Cost {
    steps: usize,
    allocation: usize,
    output: usize,
    render: crate::render::Stats,
    parallel: usize,
    nodes: usize,
    panels: usize,
    frames: usize,
    optimized: usize,
    stats: IndexMap<String, usize>,
    calls: u64,
    stream: Option<Stream>,
    end: Option<Stream>,
}

impl Cost {
    pub fn decode(vm: &Vm, data: &Json) -> Option<Self> {
        let cost: Self = serde_json::from_value(data.clone()).ok()?;
        if cost
            .stream
            .is_some_and(|stream| stream != Stream::current(vm))
            || cost.stream.is_some() != cost.end.is_some()
            || cost
                .end
                .is_some_and(|s| s.seed.is_some() && s.active.is_none())
            || cost.steps.checked_add(vm.steps)? > vm.limits.steps
            || cost.allocation.checked_add(vm.allocated)? > vm.limits.allocation
            || cost.output.checked_add(vm.output_bytes)? > vm.limits.output
            || cost.nodes.checked_add(vm.node_count)? > vm.limits.nodes
            || cost.panels > vm.limits.nodes
            || cost.frames > vm.limits.steps
        {
            return None;
        }
        cost.calls.checked_add(vm.random_calls)?;
        cost.optimized.checked_add(vm.audio.optimized_events)?;
        cost.panels.checked_add(vm.space.panel_count)?;
        cost.frames.checked_add(vm.next_id)?;
        for (k, v) in &cost.stats {
            v.checked_add(vm.svg_stats.get(k).copied().unwrap_or(0))?;
        }
        Some(cost)
    }
    pub fn apply(self, vm: &mut Vm) {
        vm.steps += self.steps;
        vm.allocated += self.allocation;
        vm.output_bytes += self.output;
        vm.render_stats += self.render;
        vm.render_stats.parallel_frames = vm
            .render_stats
            .parallel_frames
            .saturating_add(self.parallel);
        vm.node_count += self.nodes;
        vm.space.panel_count += self.panels;
        vm.next_id += self.frames;
        vm.audio.optimized_events += self.optimized;
        vm.random_calls += self.calls;
        if let Some(end) = self.end {
            vm.seed = end.seed;
            vm.active_seed = end.active;
            vm.random_position = end.position;
        }
        for (k, v) in self.stats {
            *vm.svg_stats.entry(k).or_default() += v;
        }
    }
}

pub(super) struct Meter {
    steps: usize,
    allocation: usize,
    output: usize,
    render: crate::render::Stats,
    parallel: usize,
    nodes: usize,
    panels: usize,
    pub first_id: usize,
    optimized: usize,
    pub first_node: usize,
    stats: IndexMap<String, usize>,
    calls: u64,
    stream: Stream,
    effects: [usize; 4],
}
fn effects(vm: &Vm) -> [usize; 4] {
    [
        vm.audio.events.len(),
        vm.warnings.len(),
        vm.js_modules.len(),
        vm.image_resources.len() + vm.audio_resources.len(),
    ]
}
impl Meter {
    pub fn start(vm: &Vm) -> Self {
        Self {
            steps: vm.steps,
            allocation: vm.allocated,
            output: vm.output_bytes,
            render: vm.render_stats,
            parallel: vm.render_stats.parallel_frames,
            nodes: vm.node_count,
            panels: vm.space.panel_count,
            first_id: vm.next_id,
            optimized: vm.audio.optimized_events,
            first_node: vm.nodes.len(),
            stats: vm.svg_stats.clone(),
            calls: vm.random_calls,
            stream: Stream::current(vm),
            effects: effects(vm),
        }
    }
    pub fn finish(&self, vm: &Vm) -> Option<Json> {
        if effects(vm) != self.effects {
            return None;
        }
        let calls = vm.random_calls.checked_sub(self.calls)?;
        let end = Stream::current(vm);
        let changed = end != self.stream || calls != 0;
        if changed && self.stream.seed.is_none() && calls != 0 {
            return None;
        }
        let mut stats = IndexMap::new();
        for (k, v) in &vm.svg_stats {
            if self.stats.get(k) != Some(v) {
                stats.insert(
                    k.clone(),
                    v.checked_sub(self.stats.get(k).copied().unwrap_or(0))?,
                );
            }
        }
        let cost = Cost {
            steps: vm.steps.checked_sub(self.steps)?,
            allocation: vm.allocated.checked_sub(self.allocation)?,
            output: vm.output_bytes.checked_sub(self.output)?,
            render: vm.render_stats - self.render,
            parallel: vm.render_stats.parallel_frames.checked_sub(self.parallel)?,
            nodes: vm.node_count.checked_sub(self.nodes)?,
            panels: vm.space.panel_count.checked_sub(self.panels)?,
            frames: vm.next_id.checked_sub(self.first_id)?,
            optimized: vm.audio.optimized_events.checked_sub(self.optimized)?,
            stats,
            calls,
            stream: changed.then_some(self.stream),
            end: changed.then_some(end),
        };
        serde_json::to_value(cost).ok()
    }
}
