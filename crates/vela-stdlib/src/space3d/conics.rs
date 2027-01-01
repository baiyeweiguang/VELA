//! Analytical projection and partial visibility of planar circles and ellipses.
use super::paths::{fmt, point, round_decimal, xy};
use super::visibility::{uncovered, Face, Visibility};
use super::*;
use crate::math::sincos;
use crate::path::Verb;
use std::f64::consts::{PI, TAU};

pub(super) const FULL: [Interval; 1] = [(0.0, TAU)];
type Arcs = Vec<Interval>;

// Angular intervals satisfying c + a cos(t) + b sin(t) > 0.
fn positive([c, a, b]: V3) -> Arcs {
    let radius = norm(a, b, 0.0);
    if c <= -radius {
        return Vec::new();
    }
    if c >= radius {
        return FULL.to_vec();
    }
    let half = (-c / radius).acos();
    let start = positive_mod(b.atan2(a) - half, TAU);
    let end = start + 2.0 * half;
    if end <= TAU {
        vec![(start, end)]
    } else {
        vec![(0.0, end - TAU), (start, TAU)]
    }
}

// Use libm pow explicitly here. A constant exponent can be
// strength-reduced to x*x, shifting the principal axis by a few ulps.
fn square(x: f64) -> f64 {
    x.powf(std::hint::black_box(2.0))
}

fn evaluate(center: V3, a: V3, b: V3, t: f64) -> V3 {
    let (s, c) = sincos(t);
    add(center, add(mul(a, c), mul(b, s)))
}

/// Lazily materialize the same fallback polygon for filling and occlusion.
pub(super) fn samples<'a>(
    vertices: &'a mut Polygon,
    oval: &Oval,
    at: SourceId,
    budget: &mut Budget,
) -> Res<&'a Polygon> {
    if vertices.is_empty() {
        const COUNT: usize = 64;
        budget.charge(at, COUNT, COUNT * 128)?;
        vertices.reserve(COUNT);
        for i in 0..COUNT {
            let t = TAU * (i as f64) / (COUNT as f64);
            vertices.push(evaluate(oval.center, oval.a, oval.b, t));
        }
    }
    Ok(vertices)
}

#[derive(Clone, Copy)]
pub(super) struct Ellipse {
    center: V3,
    a: V3,
    b: V3,
    rx: f64,
    ry: f64,
    angle: f64,
    sweep: u8,
}

/// Return the affine ellipse in screen coordinates, with reciprocal depth
/// in the third component for perspective projections.
pub(super) fn project(view: &View, oval: &Oval, digits: i32) -> Res<Option<Ellipse>> {
    let c = view.local(oval.center);
    let u = view.direction(oval.a);
    let v = view.direction(oval.b);
    let lens = view.lens;
    let radius = norm(u[2], v[2], 0.0);
    if c[2] + radius < view.camera.near || c[2] - radius > view.camera.far {
        return Ok(None);
    }

    let (center, a, b) = if lens.ortho {
        let center = [lens.cx + lens.fx * c[0], lens.cy - lens.fy * c[1], -c[2]];
        let axis = |[x, y, z]: V3| [lens.fx * x, -lens.fy * y, -z];
        (center, axis(u), axis(v))
    } else {
        if c[2] <= radius {
            return Ok(None);
        }
        let (q, r) = (u[2] / c[2], v[2] / c[2]);
        let d = 1.0 - q * q - r * r;
        if d < 1e-12 {
            return Ok(None);
        }
        let root = d.sqrt();
        // Complete the square for the perspective image of the unit circle.
        // Defer the principal point offset until after the perspective divide.
        let p = [lens.fx * c[0] / c[2], -lens.fy * c[1] / c[2], 1.0 / c[2]];
        let axis = |[x, y, z]: V3| {
            sub(
                [lens.fx * x / c[2], -lens.fy * y / c[2], 0.0],
                mul(p, z / c[2]),
            )
        };
        let (a, b) = (axis(u), axis(v));
        let shift = mul(add(mul(a, q), mul(b, r)), 1.0 / d);
        let center = add(sub(p, shift), [lens.cx, lens.cy, 0.0]);
        let a = add(mul(a, 1.0 / root), mul(shift, q / (1.0 + root)));
        let b = add(mul(b, 1.0 / root), mul(shift, r / (1.0 + root)));
        (center, a, b)
    };

    // The determinant gives a stable minor radius even near edge-on views.
    let xx = square(a[0]) + square(b[0]);
    let yy = square(a[1]) + square(b[1]);
    let off = a[0] * a[1] + b[0] * b[1];
    let det = a[0] * b[1] - a[1] * b[0];
    let major = ((xx + yy + norm(xx - yy, 2.0 * off, 0.0)) / 2.0).sqrt();
    if major == 0.0 || !major.is_finite() || det.abs() <= 1e-12 * square(major) {
        return Ok(None);
    }
    let minor = det.abs() / major;
    if !minor.is_finite() {
        return Err(Failure::internal(
            view.camera.at,
            "invalid coordinate or decimal precision",
        ));
    }
    if round_decimal(minor, digits) == 0.0 {
        return Ok(None);
    }
    let angle = (2.0 * off).atan2(xx - yy) * (180.0 / PI) / 2.0;
    Ok(Some(Ellipse {
        center,
        a,
        b,
        rx: major,
        ry: minor,
        angle,
        sweep: u8::from(det > 0.0),
    }))
}

impl Ellipse {
    pub fn bounds(&self) -> Bounds {
        let [x, y, _] = self.center;
        let w = norm(self.a[0], self.b[0], 0.0);
        let h = norm(self.a[1], self.b[1], 0.0);
        [x - w, y - h, x + w, y + h]
    }

    fn point(&self, t: f64) -> V3 {
        evaluate(self.center, self.a, self.b, t)
    }

    fn coefficients(&self, (n, k): Plane) -> V3 {
        [dot(n, self.center) + k, dot(n, self.a), dot(n, self.b)]
    }

    pub fn clipped(&self, view: &View) -> Arcs {
        let mut arcs = Vec::new();
        let mut outside = |n, k| arcs.extend(positive(self.coefficients((n, k))));
        let cam = &view.camera;
        let ortho = view.lens.ortho;
        outside(
            [0.0, 0.0, 1.0],
            if ortho { cam.near } else { -1.0 / cam.near },
        );
        outside(
            [-0.0, -0.0, -1.0],
            if ortho { -cam.far } else { 1.0 / cam.far },
        );
        if let Some([x, y, w, h]) = view.viewport {
            outside([1.0, 0.0, 0.0], -x - w);
            outside([-1.0, -0.0, -0.0], x);
            outside([0.0, 1.0, 0.0], -y - h);
            outside([-0.0, -1.0, -0.0], y);
        }
        arcs
    }

    fn covered(&self, face: &Face, budget: &mut Budget, at: SourceId) -> Res<Arcs> {
        budget.charge(at, face.points.len() + 1, 0)?;
        let plane = self.coefficients(face.depth);
        let scale = self.center[2].abs().max(face.max_depth);
        if plane[0] + norm(plane[1], plane[2], 0.0) <= 1e-10 * scale {
            return Ok(Vec::new());
        }
        let mut spans = positive(plane);
        // Restrict the depth interval to the interior of each projected edge.
        for &edge in &face.edges {
            budget.charge(at, spans.len(), 0)?;
            let allowed = positive(self.coefficients(edge));
            if allowed == FULL {
                continue;
            }
            let mut intersection = Vec::new();
            for (l, r) in spans {
                budget.poll(at)?;
                for &(x, y) in &allowed {
                    if l < y && x < r {
                        intersection.push((l.max(x), r.min(y)));
                    }
                }
            }
            spans = intersection;
            if spans.is_empty() {
                break;
            }
        }
        Ok(spans)
    }

    pub fn visible(
        &self,
        clips: &[Interval],
        vis: &Visibility<'_>,
        budget: &mut Budget,
        at: SourceId,
    ) -> Res<Arcs> {
        let mut hidden = clips.to_vec();
        for face in vis.candidates(self.bounds(), budget)? {
            let spans = self.covered(face, budget, at)?;
            if spans == FULL {
                return Ok(Vec::new());
            }
            budget.charge(at, spans.len(), 96 * spans.len())?;
            hidden.extend(spans);
        }
        let mut arcs = uncovered(hidden, TAU, budget, at)?;
        // A stroke crossing the parameter seam needs only one pair of caps.
        let n = arcs.len();
        if n > 1 && arcs[0].0 == 0.0 && arcs[n - 1].1 == TAU {
            arcs[0] = (arcs[n - 1].0, arcs[0].1 + TAU);
            arcs.pop();
        }
        Ok(arcs)
    }

    pub fn payload(&self, digits: i32) -> Payload {
        let mut radii = [self.rx, self.ry].map(|x| round_decimal(x, digits));
        let mut rotation = round_decimal(self.angle, 6);
        if rotation.abs() == 90. {
            radii.swap(0, 1);
            rotation = 0.;
        }
        if radii[0] == radii[1] {
            rotation = 0.;
        }
        Payload::Oval {
            center: point(self.center, digits),
            radii,
            rotation,
        }
    }

    pub fn path(
        &self,
        arcs: &[Interval],
        digits: i32,
        budget: &mut Budget,
        at: SourceId,
    ) -> Res<(String, Vec<Verb>)> {
        let [rx, ry] = [self.rx, self.ry].map(|x| round_decimal(x, digits));
        let rotation = if rx == ry {
            0.
        } else {
            round_decimal(self.angle, 6)
        };
        let command = format!(
            "A{} {} {} 0 {} ",
            fmt(rx, digits),
            fmt(ry, digits),
            fmt(rotation, 6),
            self.sweep
        );
        let full = arcs == FULL;
        let mut verbs = Vec::new();
        let mut output = String::new();
        let mut bytes = 0;
        let limit = budget.limits.string;
        let mut append = |text: &str| {
            bytes += text.len();
            if bytes <= limit {
                output.push_str(text);
            }
        };
        for &(start, end) in arcs {
            budget.poll(at)?;
            // Avoid diametrically opposite endpoints. Small rounding errors
            // near a half-turn can cause SVG to rescale the ellipse.
            let count = ((end - start) * 3.0 / TAU).ceil();
            if count == 0.0 {
                continue;
            }
            if !(count > 0.0 && count <= 4.0) {
                return Err(Failure::geometry(at, "Invalid elliptical arc interval"));
            }
            let n = count as i32;
            let first = point(self.point(start), digits);
            let mut last = first;
            // svgtypes advances its cursor to the last cubic endpoint,
            // whose binary value can differ from the requested endpoint.
            let mut from = kurbo::Point::new(first[0], first[1]);
            let mut started = false;
            for i in 1..=n {
                let p = if i == n && full {
                    first
                } else {
                    point(
                        self.point(start + (end - start) * f64::from(i) / count),
                        digits,
                    )
                };
                if p == last {
                    continue;
                }
                if !started {
                    append("M");
                    append(&xy([first[0], first[1], 0.], digits));
                    verbs.push(Verb::Move(first[0], first[1]));
                    started = true;
                }
                append(&command);
                append(&xy([p[0], p[1], 0.], digits));
                // Use the same conversion tolerance as svgtypes, directly on
                // the quantized ellipse rather than parsing a generated path.
                let arc = kurbo::SvgArc {
                    from,
                    to: kurbo::Point::new(p[0], p[1]),
                    radii: kurbo::Vec2::new(rx, ry),
                    x_rotation: rotation.to_radians(),
                    large_arc: false,
                    sweep: self.sweep != 0,
                };
                if let Some(arc) = kurbo::Arc::from_svg_arc(&arc) {
                    for seg in arc.append_iter(0.1) {
                        budget.poll(at)?;
                        if verbs.len() >= budget.limits.allocation / size_of::<Verb>() {
                            return Err(Failure::budget(
                                at,
                                "Projected curve exceeds the allocation budget",
                            ));
                        }
                        if let kurbo::PathEl::CurveTo(a, b, c) = seg {
                            from = c;
                            verbs.push(Verb::Cubic(a.x, a.y, b.x, b.y, c.x, c.y));
                        }
                    }
                } else {
                    from = arc.to;
                    verbs.push(Verb::Line(p[0], p[1]));
                }
                last = p;
            }
            if started && full {
                append("Z");
                verbs.push(Verb::Close);
            }
        }
        if bytes > limit {
            budget.string(at, bytes)?;
        }
        Ok((output, verbs))
    }
}
