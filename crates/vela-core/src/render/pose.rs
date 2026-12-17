//! Interpolation at subframe times. A degenerate intermediate basis retains
//! the authored cut by returning None.

use super::*;
use crate::math::sincos;

pub(super) fn rotation(degrees: f64) -> (f64, f64) {
    sincos(positive_mod(degrees, 360.0).to_radians())
}

pub(super) fn rotate_vector(v: V3, axis: V3, (s, c): (f64, f64)) -> V3 {
    add(
        add(mul(v, c), mul(cross(axis, v), s)),
        mul(axis, dot(axis, v) * (1.0 - c)),
    )
}

type Basis = [V3; 3];

fn length([x, y, z]: V3) -> f64 {
    norm(x, y, z)
}

struct Factors {
    rotation: Basis,
    upper: Basis,
}

// Positive orientation QR. The last scale records reflection.
fn factors(m: &Matrix) -> Option<Factors> {
    let x = unit_direction(m[0], 0).ok()?;
    let z = unit_direction(cross(x, m[1]), 0).ok()?;
    let y = cross(z, x);
    let sy = dot(y, m[1]);
    let sz = dot(z, m[2]);
    if sy <= length(m[1]) * 1e-12 || sz.abs() <= length(m[2]) * 1e-12 {
        return None;
    }
    Some(Factors {
        rotation: [x, y, z],
        upper: [
            [length(m[0]), 0.0, 0.0],
            [dot(x, m[1]), sy, 0.0],
            [dot(x, m[2]), dot(y, m[2]), sz],
        ],
    })
}

fn orientation(a: Basis, b: Basis, t: f64) -> Basis {
    if a == b {
        return a;
    }
    // Relative rotation b @ a.T. Choose a well-conditioned quaternion
    // component even when the angle is almost exactly pi.
    let [xx, yx, zx] = linear(&b, [a[0][0], a[1][0], a[2][0]]);
    let [xy, yy, zy] = linear(&b, [a[0][1], a[1][1], a[2][1]]);
    let [xz, yz, zz] = linear(&b, [a[0][2], a[1][2], a[2][2]]);
    let (mut w, axis) = if xx + yy + zz > 0.0 {
        (1.0 + xx + yy + zz, [zy - yz, xz - zx, yx - xy])
    } else if xx >= yy && xx >= zz {
        (zy - yz, [1.0 + xx - yy - zz, xy + yx, xz + zx])
    } else if yy >= zz {
        (xz - zx, [xy + yx, 1.0 + yy - xx - zz, yz + zy])
    } else {
        (yx - xy, [xz + zx, yz + zy, 1.0 + zz - xx - yy])
    };
    let n = length(axis);
    if n < 1e-15 {
        return a;
    }
    // Both arcs are equally short at a half-turn. Keep the positive dominant
    // component instead of choosing a sign from roundoff.
    if w.abs() <= 1e-15 {
        w = 0.0;
    }
    let degrees = n.atan2(w.abs()).to_degrees();
    let angle = rotation(2.0 * degrees * t);
    let axis = mul(axis, if w < 0.0 { -1.0 / n } else { 1.0 / n });
    a.map(|v| rotate_vector(v, axis, angle))
}

fn matrix(a: Matrix, b: Matrix, t: f64) -> Option<Matrix> {
    let mut out = a;
    if a[3] != b[3] {
        out[3] = lerp(a[3], b[3], t);
    }
    if a[..3] == b[..3] {
        return (dot(cross(a[0], a[1]), a[2]) != 0.0).then_some(out);
    }
    let left = factors(&a)?;
    let right = factors(&b)?;
    if (left.upper[2][2] < 0.0) != (right.upper[2][2] < 0.0) {
        return None;
    }
    let basis = orientation(left.rotation, right.rotation, t);
    for (j, column) in out[..3].iter_mut().enumerate() {
        *column = linear(&basis, lerp(left.upper[j], right.upper[j], t));
        if column.iter().any(|x| x.abs() > 1e24) {
            return None;
        }
    }
    Some(out)
}

fn interpolate(a: f64, b: f64, t: f64) -> f64 {
    a * (1.0 - t) + b * t
}

fn interpolate_camera(a: Camera, b: Camera, t: f64) -> Option<Camera> {
    let f = unit_direction(sub(a.target, a.eye), a.at).ok()?;
    let g = unit_direction(sub(b.target, b.eye), b.at).ok()?;
    if dot(f, g) <= -1.0 + 1e-14 || dot(a.up, b.up) <= -1.0 + 1e-14 {
        return None;
    }
    let camera = Camera {
        eye: lerp(a.eye, b.eye, t),
        target: lerp(a.target, b.target, t),
        up: unit_direction(lerp(a.up, b.up, t), a.at).ok()?,
        near: interpolate(a.near, b.near, t),
        far: interpolate(a.far, b.far, t),
        at: a.at,
    };
    if camera.near >= camera.far {
        return None;
    }
    camera_axes(&camera).ok()?;
    Some(camera)
}

impl Scene {
    pub(crate) fn pose(&self, index: usize) -> (Camera, Lens) {
        let mut camera = self.cameras.get(index).copied().unwrap_or(self.camera);
        if let Some(track) = &self.orbit {
            if index > 0 && track.angle != 0.0 {
                camera = orbit(&camera, track.rotations[index - 1]);
            }
        }
        (camera, self.lenses.get(index).copied().unwrap_or(self.lens))
    }

    pub(super) fn mix(
        &self,
        index: usize,
        t: f64,
        degrees: f64,
    ) -> Option<(Camera, Lens, Vec<Matrix>)> {
        let mut camera = if self.cameras.is_empty() {
            self.camera
        } else {
            let (a, b) = (self.cameras[index], self.cameras[index + 1]);
            if a == b {
                a
            } else {
                interpolate_camera(a, b, t)?
            }
        };
        let lens = if self.lenses.is_empty() {
            self.lens
        } else {
            let (a, b) = (self.lenses[index], self.lenses[index + 1]);
            if a.ortho != b.ortho {
                return None;
            }
            let lens = Lens {
                fx: interpolate(a.fx, b.fx, t),
                fy: interpolate(a.fy, b.fy, t),
                cx: interpolate(a.cx, b.cx, t),
                cy: interpolate(a.cy, b.cy, t),
                ortho: a.ortho,
            };
            if lens.fx.min(lens.fy) <= 0. {
                return None;
            }
            lens
        };
        let matrices = self
            .transforms
            .iter()
            .map(|track| matrix(track[index], track[index + 1], t))
            .collect::<Option<_>>()?;
        if degrees != 0. {
            camera = orbit(&camera, rotation(degrees));
        }
        Some((camera, lens, matrices))
    }
}
