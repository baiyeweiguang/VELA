use crate::host::{Options, RenderTimings};
use serde_json::Value as Json;
/// Work performed by the projection kernel.
#[derive(Debug, Default, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Stats {
    pub scenes: usize,
    pub frames: usize,
    pub steps: usize,
    pub allocated: usize,
    pub topology_hits: usize,
    pub vertex_hits: usize,
}

impl Stats {
    fn combine(self, rhs: Self, f: impl Fn(usize, usize) -> usize) -> Self {
        Self {
            scenes: f(self.scenes, rhs.scenes),
            frames: f(self.frames, rhs.frames),
            steps: f(self.steps, rhs.steps),
            allocated: f(self.allocated, rhs.allocated),
            topology_hits: f(self.topology_hits, rhs.topology_hits),
            vertex_hits: f(self.vertex_hits, rhs.vertex_hits),
        }
    }
}

impl std::ops::Sub for Stats {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        self.combine(rhs, usize::saturating_sub)
    }
}

impl std::ops::AddAssign for Stats {
    fn add_assign(&mut self, rhs: Self) {
        *self = self.combine(rhs, usize::saturating_add);
    }
}

pub fn report(out: &mut Json, options: &Options, stats: &Stats, timings: &RenderTimings) {
    use serde_json::json;
    out["projection_digits"] = json!(options.projection_digits);
    out["backend3d"] = json!({"used":"rust","counters":stats});
    if options.profile3d {
        let t = timings;
        out["backend3d"]["timings"] = json!({
            "collect":t.collect.as_secs_f64(), "kernel":t.kernel.as_secs_f64(),
            "assemble":t.assemble.as_secs_f64(),
        });
    }
}
