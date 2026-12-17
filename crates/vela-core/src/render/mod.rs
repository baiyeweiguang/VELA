//! Whole-scene projection, visibility and SVG animation scheduling.
mod budget;
mod conics;
mod contours;
mod frames;
mod geometry;
pub(crate) mod paths;
mod pose;
mod types;
mod visibility;
mod workers;

pub(crate) use crate::math::norm;
pub(crate) use budget::*;
pub(crate) use geometry::*;
pub(crate) use types::*;

use crate::space3d::{Orbit as Clock, ShadowLight, ShapeStyle};

/// Work performed by the projection kernel. An aliased closing frame does
/// not cost a second render. Probe frames are counted separately.
#[derive(Debug, Default, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Stats {
    pub scenes: usize,
    pub frames: usize,
    pub refinement_frames: usize,
    pub steps: usize,
    pub allocated: usize,
    pub topology_hits: usize,
    pub vertex_hits: usize,
    #[serde(skip)]
    pub parallel_frames: usize,
}

impl Stats {
    fn combine(self, rhs: Self, f: impl Fn(usize, usize) -> usize) -> Self {
        Self {
            scenes: f(self.scenes, rhs.scenes),
            frames: f(self.frames, rhs.frames),
            refinement_frames: f(self.refinement_frames, rhs.refinement_frames),
            steps: f(self.steps, rhs.steps),
            allocated: f(self.allocated, rhs.allocated),
            topology_hits: f(self.topology_hits, rhs.topology_hits),
            vertex_hits: f(self.vertex_hits, rhs.vertex_hits),
            parallel_frames: f(self.parallel_frames, rhs.parallel_frames),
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

#[derive(Default)]
pub(crate) struct Schedule {
    pub lights: Vec<Vec<ShadowLight>>,
}
mod assembly;
pub(crate) mod encoding;
mod interpolation;
mod output;
mod schedule;
mod shadows;
pub(crate) use output::draw;

#[cfg(test)]
mod tests;
