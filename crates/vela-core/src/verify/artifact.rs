//! Validate the actual encoded media, under an intentionally narrow SVG profile.
//! Coordinates and times are rational. No dependency on the renderer's sampler.
use super::{
    animation::{keyframes, Clock, Phase},
    number::*,
    Check,
};
use crate::Node;
use num_traits::{One, ToPrimitive, Zero};

pub(super) type Point = [Q; 2];
#[derive(Clone, Copy)]
pub(super) enum CenterRead {
    Position,
    LeftPosition,
    Velocity,
    LeftVelocity,
}
impl CenterRead {
    pub fn parse(op: &str) -> Option<Self> {
        match op {
            "@center" => Some(Self::Position),
            "@leftCenter" => Some(Self::LeftPosition),
            "@speedCenter" => Some(Self::Velocity),
            "@leftSpeedCenter" => Some(Self::LeftVelocity),
            _ => None,
        }
    }
    pub fn left(self) -> bool {
        matches!(self, Self::LeftPosition | Self::LeftVelocity)
    }
    pub fn velocity(self) -> bool {
        matches!(self, Self::Velocity | Self::LeftVelocity)
    }
}

pub(super) enum CircleRead {
    Radius,
    Center(CenterRead),
}

pub(super) struct Circle {
    pub pts: Vec<Point>,
    pub times: Vec<Q>,
    pub r: Q,
    pub clock: Option<Clock>,
}
pub(super) fn attr<'a>(n: &'a Node, k: &str) -> Check<&'a str> {
    n.attrs
        .get(k)
        .map(String::as_str)
        .ok_or_else(|| format!("Missing {}.{k}", n.name))
}
fn only(n: &Node, keys: &[&str]) -> Check<()> {
    if n.namespace != crate::svg::SVG || n.attrs.keys().any(|k| !keys.contains(&k.as_str())) {
        return Err(format!("Unsupported SVG attributes on {}", n.name));
    }
    Ok(())
}
pub(super) fn coord(s: &str) -> Check<Q> {
    if !s
        .bytes()
        .all(|c| c.is_ascii_digit() || b".+-eE".contains(&c))
    {
        return Err("Expected unitless SVG coordinates".into());
    }
    decimal(s)
}
pub(super) fn read_circle(n: &Node) -> Check<Circle> {
    only(
        n,
        &[
            "id",
            "cx",
            "cy",
            "r",
            "fill",
            "stroke",
            "stroke-width",
            "opacity",
        ],
    )?;
    let r = coord(attr(n, "r")?)?;
    if r.is_negative() {
        return Err("Negative radius".into());
    }
    let mut axes = [vec![coord(attr(n, "cx")?)?], vec![coord(attr(n, "cy")?)?]];
    let mut timing = None;
    let mut times = None;
    for a in &n.children {
        if a.name != "animate"
            || !a.children.is_empty()
            || a.attrs.get("calcMode").is_some_and(|x| x != "linear")
        {
            return Err("Only direct linear SVG animations are supported".into());
        }
        only(
            a,
            &[
                "attributeName",
                "dur",
                "values",
                "repeatCount",
                "fill",
                "calcMode",
                "keyTimes",
                "begin",
            ],
        )?;
        let clock = Clock::track(a)?;
        if !clock.begin.is_zero() {
            return Err("Dedicated circle solver requires zero begin".into());
        }
        if timing.as_ref().is_some_and(|x| *x != clock) {
            return Err("Incompatible animation clocks".into());
        }
        timing = Some(clock);
        let index = match attr(a, "attributeName")? {
            "cx" => 0,
            "cy" => 1,
            _ => return Err("Only cx and cy may animate".into()),
        };
        if axes[index].len() != 1 {
            return Err("Multiple animations on one axis".into());
        }
        let values = keyframes::coordinates(attr(a, "values")?)?;
        let grid = keyframes::key_times(a, values.len())?;
        if times.as_ref().is_some_and(|other| other != &grid) {
            return Err("Incompatible axis clocks".into());
        }
        times = Some(grid);
        axes[index] = values;
    }
    let count = axes[0].len().max(axes[1].len());
    for v in &mut axes {
        if v.len() == 1 {
            v.resize(count, v[0].clone())
        }
        if v.len() != count {
            return Err("Incompatible axis clocks".into());
        }
    }
    let [xs, ys] = axes;
    Ok(Circle {
        pts: xs.into_iter().zip(ys).map(|(x, y)| [x, y]).collect(),
        r,
        clock: timing,
        times: times.unwrap_or_else(|| vec![Q::zero()]),
    })
}
impl Circle {
    pub(super) fn at(&self, t: &Q, read: CenterRead) -> Check<(Point, usize)> {
        let left = read.left();
        if t.is_negative() || (left && t.is_zero()) {
            return Err("Expected a nonnegative timestamp and a positive left limit".into());
        }
        let phase = self
            .clock
            .as_ref()
            .map(|clock| (clock.phase(t, left), &clock.period));
        let (u, period) = match phase {
            Some((Phase::Active(u), period)) => (u, period),
            Some((Phase::Underlying, _)) => return Err("Expected an active circle".into()),
            _ => {
                let i = self.pts.len() - 1;
                let p = if read.velocity() {
                    [Q::zero(), Q::zero()]
                } else {
                    self.pts[i].clone()
                };
                return Ok((p, i));
            }
        };
        let mut i = self.times.partition_point(|t| t <= &u).saturating_sub(1);
        if read.velocity() {
            if left && i > 0 && self.times[i] == u {
                i -= 1;
            }
            let dt = (&self.times[i + 1] - &self.times[i]) * period;
            return Ok((sub(&self.pts[i + 1], &self.pts[i]).map(|v| v / &dt), i));
        }
        if i + 1 == self.pts.len() || self.times[i] == u {
            return Ok((self.pts[i].clone(), i));
        }
        let delta = sub(&self.pts[i + 1], &self.pts[i]);
        let x = (u - &self.times[i]) / (&self.times[i + 1] - &self.times[i]);
        Ok((
            [
                &self.pts[i][0] + &delta[0] * &x,
                &self.pts[i][1] + &delta[1] * x,
            ],
            i,
        ))
    }
}
// The strict baseline profile is a view of the same decoded XML used by
// individual claims. Do not infer eligibility from rendered circles.
impl super::svg::Scene {
    pub(super) fn baseline_circles(&self) -> Check<&Node> {
        if !self.circle_profile {
            return Err("Expected isolated circles within the baseline budget".into());
        }
        let root = &self.elements[0].node;
        only(root, &["xmlns", "width", "height", "viewBox"])?;
        let v = attr(root, "viewBox")?
            .split_ascii_whitespace()
            .map(coord)
            .collect::<Check<Vec<_>>>()?;
        if v.len() != 4 || v[2] <= Q::zero() || v[3] <= Q::zero() {
            return Err("Expected a positive viewBox".into());
        }
        // The profile excludes preserveAspectRatio overrides. SVG's default
        // xMidYMid meet applies the smaller scale on both axes.
        let scale =
            (coord(attr(root, "width")?)? / &v[2]).min(coord(attr(root, "height")?)? / &v[3]);
        if scale <= Q::zero() {
            return Err("Expected a positive fixed viewport".into());
        }
        let mut count = 0;
        for &i in &self.elements[0].children {
            let n = &self.elements[i].node;
            count += self.circle(attr(n, "id")?)?.pts.len();
            if count > 65536 {
                return Err("Too many circle keyframes".into());
            }
        }
        Ok(root)
    }
    pub fn segments(&self, id: &str) -> Check<usize> {
        Ok(self.circle(id)?.pts.len())
    }
    // Resolve the selected instant without converting timestamps to floats.
    pub fn offset(&self, id: &str, t: &Q, target: &Point, read: CenterRead) -> Check<Sample> {
        let (p, segment) = self.circle(id)?.at(t, read)?;
        let diff = sub(&p, target);
        Ok((dot(&diff, &diff), t.clone(), segment))
    }
    pub fn distances(&self, id: &str, other: Option<&str>) -> Check<Extrema> {
        self.relative(id, other, &[Q::zero(), Q::zero()], true)
    }
    pub(super) fn relative(
        &self,
        id: &str,
        other: Option<&str>,
        target: &Point,
        closed: bool,
    ) -> Check<Extrema> {
        let a = self.circle(id)?;
        let b = other.map(|id| self.circle(id)).transpose()?;
        let mut n = a.pts.len();
        if let Some(b) = b {
            if a.clock.is_some() && b.clock.is_some() && (a.clock != b.clock || a.times != b.times)
            {
                return Err("Circle clocks differ".into());
            }
            n = n.max(b.pts.len());
        }
        let delta = |i: usize| {
            let p = &a.pts[i % a.pts.len()];
            if let Some(b) = b {
                sub(p, &b.pts[i % b.pts.len()])
            } else {
                sub(p, target)
            }
        };
        let origin = delta(0);
        let init = (dot(&origin, &origin), Q::zero(), 0);
        let mut out = Extrema {
            min: init.clone(),
            max: init,
            radii: b.map_or_else(Q::zero, |b| &a.r + &b.r),
            last: None,
        };
        let clock = if a.clock.is_some() { a } else { b.unwrap_or(a) };
        let time = |i: usize, t: Q| {
            (&clock.times[i] + t * (&clock.times[i + 1] - &clock.times[i]))
                * &clock.clock.as_ref().unwrap().period
        };
        for i in 0..n - 1 {
            for (t, q) in segment(&delta(i), &delta(i + 1)) {
                if q < out.min.0 {
                    out.min = (q, time(i, t), i)
                } else if q > out.max.0 {
                    out.max = (q, time(i, t), i)
                }
            }
        }
        // Strict updates above keep the earliest occurrence in case of a tie.
        // Only a new extremum at the excluded endpoint needs special handling.
        if let Some(timing) = clock.clock.as_ref().filter(|c| c.repeats() || !closed) {
            let end = &timing.period;
            if out.min.1 == *end || out.max.1 == *end {
                out.last = Some(LastSegment {
                    start: delta(n - 2),
                    end: delta(n - 1),
                    duration: end * (Q::one() - &clock.times[n - 2]),
                    period: end.clone(),
                });
            }
        }
        Ok(out)
    }
}
use num_traits::Signed;
// The norm squared of a linear segment has its extrema at the ends
// and the perpendicular projection of the origin, clamped to the segment.
pub(super) fn segment(p: &Point, end: &Point) -> [(Q, Q); 3] {
    let d = sub(end, p);
    let length = dot(&d, &d);
    let u = if length.is_zero() {
        Q::zero()
    } else {
        (-dot(p, &d) / length).clamp(Q::zero(), Q::one())
    };
    let v = [&p[0] + &d[0] * &u, &p[1] + &d[1] * &u];
    [
        (Q::zero(), dot(p, p)),
        (u, dot(&v, &v)),
        (Q::one(), dot(end, end)),
    ]
}
pub(super) fn dot(a: &Point, b: &Point) -> Q {
    &a[0] * &b[0] + &a[1] * &b[1]
}
pub(super) fn sub(a: &Point, b: &Point) -> Point {
    [&a[0] - &b[0], &a[1] - &b[1]]
}
pub type Sample = (Q, Q, usize);
struct LastSegment {
    start: Point,
    end: Point,
    duration: Q,
    period: Q,
}
pub struct Extrema {
    min: Sample,
    max: Sample,
    radii: Q,
    last: Option<LastSegment>,
}
impl Extrema {
    // SMIL repeats on [0, period). A limit equal to the threshold need not
    // be attained. For a strict violation, move inside the final segment by
    // a rational fraction u small enough to preserve the violation.
    fn witness(&self, sample: &Sample, threshold: &Q) -> Option<Sample> {
        let Some(last) = self.last.as_ref().filter(|s| s.period == sample.1) else {
            return Some(sample.clone());
        };
        let margin = (&sample.0 - threshold).abs();
        if margin.is_zero() {
            return None;
        }
        // | ‖end + u*d‖² - ‖end‖² | ≤ u (2|end·d| + ‖d‖²) for 0 ≤ u ≤ 1.
        let d = sub(&last.start, &last.end);
        let bound = int(2) * dot(&last.end, &d).abs() + dot(&d, &d);
        let u = &margin / (int(2) * (&margin + bound));
        let p = [&last.end[0] + &u * &d[0], &last.end[1] + &u * &d[1]];
        Some((dot(&p, &p), &last.period - u * &last.duration, sample.2))
    }
    // Display only. The actual verdict compares rational squares below.
    pub fn approx_radial_error(&self, r: &Q) -> Option<f64> {
        let r = r.to_f64()?;
        let lo = self.min.0.to_f64()?.sqrt();
        let hi = self.max.0.to_f64()?.sqrt();
        let err = (hi - r).abs().max((r - lo).abs());
        err.is_finite().then_some(err)
    }
    pub fn radial(&self, r: &Q, e: &Q) -> Check<Option<Sample>> {
        if r.is_negative() || e.is_negative() {
            return Err("Expected nonnegative radius and tolerance".into());
        }
        let lower = (r - e).pow(2);
        let upper = (r + e).pow(2);
        if r > e && self.min.0 < lower {
            Ok(self.witness(&self.min, &lower))
        } else if self.max.0 > upper {
            Ok(self.witness(&self.max, &upper))
        } else {
            Ok(None)
        }
    }
    // Compare squared distances exactly. For strict inequalities the only
    // equality may occur at the excluded left limit of the next cycle.
    pub(super) fn violation(&self, op: &str, d: &Q) -> Check<Option<Sample>> {
        if d.is_negative() {
            return match op {
                ">" | "≥" | ">=" => Ok(None),
                "<" | "≤" | "<=" | "=" | "==" => Ok(self.witness(&self.min, &int(-1))),
                _ => Err("Unsupported distance comparison".into()),
            };
        }
        let q = d.pow(2);
        let sample = match op {
            ">" if self.min.0 <= q => &self.min,
            "≥" | ">=" if self.min.0 < q => &self.min,
            "<" if self.max.0 >= q => &self.max,
            "≤" | "<=" if self.max.0 > q => &self.max,
            "=" | "==" if self.min.0 != q => &self.min,
            "=" | "==" if self.max.0 != q => &self.max,
            ">" | "≥" | ">=" | "<" | "≤" | "<=" | "=" | "==" => return Ok(None),
            _ => return Err("Unsupported distance comparison".into()),
        };
        Ok(self.witness(sample, &q))
    }
    pub fn collision(&self, gap: &Q) -> Check<Option<Sample>> {
        if gap.is_negative() {
            return Err("Expected a nonnegative gap".into());
        }
        self.violation(">", &(&self.radii + gap))
    }
}
pub fn evidence((q, t, i): &Sample) -> serde_json::Value {
    serde_json::json!({"segment":i,"time_seconds":t.to_f64(),"time":t.to_string(),"squared_distance":q.to_string(),"distance_approx":q.to_f64().map(f64::sqrt)})
}
