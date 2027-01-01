//! Projection of validated world-space shapes into ordered visible paths.
//! The caller owns source lookup, storage, cancellation and work limits.
mod budget;
mod conics;
mod contours;
pub mod encoding;
mod frames;
mod geometry;
mod keys;
pub(crate) mod model;
pub mod paths;
pub mod primitives;
pub mod projection;
pub(crate) mod scene;
mod types;
mod visibility;

pub use crate::geometry::{add, cross, dot, lerp, linear, mul, sub};
pub use crate::math::norm;
pub use budget::*;
pub use frames::{visible, VertexCache};
pub use geometry::*;
pub use keys::vertex_key;
pub use types::*;

#[cfg(test)]
mod angles_tests;
mod faces;
pub use faces::*;
pub mod shadows;
pub mod transform;
pub use shadows::ShadowLight;
pub mod raster;
impl shadows::Meter for crate::host::Budget {
    type Error = crate::Error;
    fn charge(&mut self, at: usize, steps: usize, bytes: usize) -> crate::Result<()> {
        self.charge(at, steps, bytes)
    }
    fn check_length(&self, at: usize, len: usize) -> crate::Result<()> {
        if len > self.limits.string {
            return Err(self.exceeded(at, "string", len));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
