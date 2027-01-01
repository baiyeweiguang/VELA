//! Numeric geometry for std:3d, also used by the projection backend.
mod curves;
mod exact;
mod extrude;
pub mod solids;
pub mod surfaces;
use crate::math::{norm, sincos};
pub use curves::Curve;
pub use exact::ExactSum;
pub use extrude::Contours;
pub type V3 = [f64; 3];
pub const PARAM_RANGE: &str =
    "3D parameters must be finite numbers with absolute value at most 1e24";

pub const EXPORTS: &[&str] = crate::binding::registry::MODEL;

/// Host resource limits and output representation. Build each mesh directly
/// in its final storage without allocating an intermediate copy of its rows.
pub trait Model {
    type Error;
    type Row;
    fn invalid(&self, message: impl Into<String>) -> Self::Error;
    fn charge(&mut self, steps: usize, bytes: usize) -> Result<(), Self::Error>;
    fn capacity(&mut self, n: usize, added: usize) -> Result<(), Self::Error>;
    fn vertex(point: V3) -> Self::Row;
    fn indices(ids: impl IntoIterator<Item = usize>) -> Self::Row;
    fn mesh(
        vertices: Vec<Self::Row>,
        faces: Vec<Self::Row>,
        edges: Option<Vec<Self::Row>>,
    ) -> Self::Row;

    fn reserve(&mut self, vertices: usize, faces: usize) -> Result<(), Self::Error> {
        self.capacity(vertices.max(faces).max(3), 0)?;
        self.charge(8 * vertices + 6 * faces, 224 * vertices + 256 * faces)
    }
    fn unit(&self, v: V3) -> Result<V3, Self::Error> {
        normalized(v).ok_or_else(|| self.invalid("Cannot normalize a zero or non-finite vector"))
    }
}

pub fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub fn mul(a: V3, k: f64) -> V3 {
    [a[0] * k, a[1] * k, a[2] * k]
}
pub fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
pub fn lerp(a: V3, b: V3, t: f64) -> V3 {
    add(mul(a, 1. - t), mul(b, t))
}

// Both an orientation basis and an affine matrix start with three columns.
pub fn linear<const N: usize>(m: &[V3; N], p: V3) -> V3 {
    add(add(mul(m[0], p[0]), mul(m[1], p[1])), mul(m[2], p[2]))
}
pub fn normalized(v: V3) -> Option<V3> {
    let scale = v[0].abs().max(v[1].abs()).max(v[2].abs());
    if scale == 0. || !scale.is_finite() {
        return None;
    }
    let scaled = v.map(|x| x / scale);
    let length = norm(scaled[0], scaled[1], scaled[2]);
    Some(scaled.map(|x| x / length))
}

pub fn close_ring<M: Model, const N: usize>(
    ctx: &M,
    points: &mut Vec<[f64; N]>,
) -> Result<bool, M::Error> {
    if points.first() != points.last() {
        return Ok(false);
    }
    points.pop();
    if points.len() < 3 || points.iter().all(|p| *p == points[0] || *p == points[1]) {
        return Err(ctx.invalid("A closed contour or path needs at least three points"));
    }
    Ok(true)
}

fn length([x, y, z]: V3) -> f64 {
    norm(x, y, z)
}

// The local Z axis follows the tangent. Start with the least parallel
// world axis, then use the shortest rotation between successive tangents.
fn first_axis<M: Model>(ctx: &M, t: V3) -> Result<V3, M::Error> {
    let mut axis = [1., 0., 0.];
    for candidate in [[0., 1., 0.], [0., 0., 1.]] {
        if dot(candidate, t).abs() < dot(axis, t).abs() {
            axis = candidate;
        }
    }
    ctx.unit(cross(t, cross(axis, t)))
}

fn transport_axis<M: Model>(ctx: &M, x: V3, a: V3, b: V3) -> Result<V3, M::Error> {
    let denom = 1. + dot(a, b);
    if denom < 1e-12 {
        return Err(ctx.invalid("Adjacent sweep path segments cannot point in opposite directions"));
    }
    let x = sub(x, mul(add(a, b), dot(x, b) / denom));
    ctx.unit(cross(b, cross(x, b)))
}

fn twist_axis(x: V3, t: V3, angle: f64) -> V3 {
    if angle == 0. {
        return x;
    }
    let (s, c) = sincos(angle);
    add(mul(x, c), mul(cross(t, x), s))
}
