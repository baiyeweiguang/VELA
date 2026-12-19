//! A fixed orthographic view can turn a 3D motion into a planar similarity.
//! Check its action on the projected basis, then on the actual visible paths.
use super::*;
use crate::builtins::decimal;

#[derive(PartialEq)]
pub(super) struct Similarity {
    pub(super) pivot: [f64; 2],
    pub(super) poses: Vec<Pose>,
}

#[derive(PartialEq)]
pub(super) struct Pose {
    pub(super) delta: [f64; 2],
    pub(super) degrees: f64,
    scale: f64,
}

impl Similarity {
    pub(super) fn project(
        scene: &Scene,
        matrices: &[Matrix],
        project: impl Fn(V3) -> [f64; 2],
    ) -> Option<Self> {
        let (camera, lens) = scene.pose(0);
        let reference = matrices[0];
        // Use one pivot across the scene so fixed local placements cancel
        // out of a shared parent motion.
        let [ox, oy] = project(sub(reference[3], camera.eye));
        let pivot = [lens.cx, lens.cy];
        let basis = [
            project(reference[0]),
            project(reference[1]),
            project(reference[2]),
        ];
        let norm = |[x, y]: [f64; 2]| x * x + y * y;
        let axis = (0..3).max_by(|&i, &j| norm(basis[i]).total_cmp(&norm(basis[j])))?;
        let [u, v] = basis[axis];
        let length = norm([u, v]);
        if length == 0. || !length.is_finite() {
            return None;
        }
        let mut previous = 0.;
        let mut poses = Vec::with_capacity(matrices.len());
        for (i, matrix) in matrices.iter().enumerate() {
            if scene.pose(i) != (camera, lens) {
                return None;
            }
            // Complex multiplication by a + bi must map all three columns,
            // including any direction parallel to the line of sight.
            let [x, y] = project(matrix[axis]);
            let a = (x * u + y * v) / length;
            let b = (y * u - x * v) / length;
            let scale = paths::round_decimal(a.hypot(b), 10);
            if !scale.is_finite() || scale <= 0. {
                return None;
            }
            for (column, [x, y]) in matrix.iter().zip(basis) {
                let [px, py] = project(*column);
                if (a * x - b * y - px).hypot(b * x + a * y - py) > 1e-9 * length.sqrt() * scale {
                    return None;
                }
            }
            let angle = paths::round_decimal(b.atan2(a).to_degrees(), 9);
            let degrees = angle + 360. * ((previous - angle) / 360.).round_ties_even();
            if (degrees - previous).abs() >= 180. {
                return None;
            }
            previous = degrees;
            let [px, py] = project(sub(matrix[3], camera.eye));
            let delta = [px - (a * ox - b * oy), py - (b * ox + a * oy)]
                .map(|x| paths::round_decimal(x, 9));
            if delta.iter().any(|v| !v.is_finite() || v.abs() > 1e12) {
                return None;
            }
            poses.push(Pose {
                delta,
                degrees,
                scale,
            });
        }
        Some(Self { pivot, poses })
    }

    pub(super) fn scales(&self) -> bool {
        self.poses.iter().any(|p| p.scale != 1.)
    }

    pub(super) fn matches(
        &self,
        vm: &mut Vm,
        at: usize,
        track: &Track,
        slack: &mut f64,
    ) -> Result<bool> {
        let tolerance = vm.options.visual_error.unwrap_or(0.15);
        let [cx, cy] = self.pivot;
        let mut base = Vec::new();
        let mut previous = None;
        let mut radius: f64 = 0.;
        let mut error: f64 = 0.;
        for (i, (pose, value)) in self.poses.iter().zip(&track.values).enumerate() {
            let Some(Payload::Path(d)) = value else {
                return Ok(false);
            };
            if track.linear && !track.shared && previous.is_some_and(|p| !compatible(p, d)) {
                return Ok(false);
            }
            previous = Some(d.as_str());
            let Some(path) = encoding::projected_points(vm, at, d)? else {
                return Ok(false);
            };
            if i == 0 {
                base = path;
                for &(cmd, x, y) in &base {
                    if cmd == b'Z' {
                        continue;
                    }
                    radius = radius.max((x - cx).hypot(y - cy));
                }
                continue;
            }
            if path.len() != base.len() {
                return Ok(false);
            }
            let (sin, cos) = crate::math::sincos(pose.degrees.to_radians());
            let [dx, dy] = pose.delta;
            for (&(cmd, x, y), (op, px, py)) in base.iter().zip(path) {
                if cmd != op {
                    return Ok(false);
                }
                if cmd == b'Z' {
                    continue;
                }
                let (x, y) = (x - cx, y - cy);
                let ex = cx + dx + pose.scale * (x * cos - y * sin) - px;
                let ey = cy + dy + pose.scale * (x * sin + y * cos) - py;
                if !ex.is_finite() || !ey.is_finite() {
                    return Ok(false);
                }
                error = error.max(ex.hypot(ey));
            }
        }
        // A rotating point follows an arc while SVG path interpolation uses
        // a chord. Bound that difference by max |p''| / 8 on each interval.
        let mut bend: f64 = 0.;
        if track.linear {
            for pair in self.poses.windows(2) {
                let (a, b) = (&pair[0], &pair[1]);
                let angle = (a.degrees - b.degrees).to_radians().abs();
                bend = bend.max(
                    radius
                        * angle
                        * (angle * a.scale.max(b.scale) + 2. * (a.scale - b.scale).abs())
                        / 8.,
                );
            }
        }
        *slack = tolerance - (error + bend);
        Ok(*slack >= 0.)
    }

    pub(super) fn tracks(
        &self,
        times: &[String],
        linear: bool,
    ) -> Vec<(&'static str, encoding::Encoded)> {
        let mut result = Vec::new();
        let mut add = |kind, values: Vec<String>| {
            if values.windows(2).any(|w| w[0] != w[1]) {
                result.push((kind, encoding::holds(&values, times, !linear)));
            }
        };
        let [cx, cy] = self.pivot;
        let pair = |x, y| format!("{} {}", decimal(x), decimal(y));
        // Translate the pivot, rotate about it, then scale around the same
        // pivot. SVG scale uses the origin, so compensate by (1-s) * pivot.
        let rotating = self.poses.iter().any(|p| p.degrees != 0.);
        let shift = |p: &Pose| [cx * (1. - p.scale), cy * (1. - p.scale)];
        add(
            "translate",
            self.poses
                .iter()
                .map(|p| {
                    let [x, y] = if rotating { [0., 0.] } else { shift(p) };
                    pair(p.delta[0] + x, p.delta[1] + y)
                })
                .collect(),
        );
        if rotating {
            let pivot = pair(cx, cy);
            add(
                "rotate",
                self.poses
                    .iter()
                    .map(|p| format!("{} {pivot}", decimal(p.degrees)))
                    .collect(),
            );
            if self.scales() {
                add(
                    "translate",
                    self.poses
                        .iter()
                        .map(|p| {
                            let [x, y] = shift(p);
                            pair(x, y)
                        })
                        .collect(),
                );
            }
        }
        add(
            "scale",
            self.poses.iter().map(|p| decimal(p.scale)).collect(),
        );
        result
    }
}
