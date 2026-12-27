//! Validate the actual encoded media, under an intentionally narrow SVG profile.
//! Coordinates and times are rational. No dependency on the renderer's sampler.
use super::{number::*, Check};
use crate::{media, Node};
use num_traits::{One, ToPrimitive, Zero};
use std::collections::HashMap;

pub struct Wav {
    pub frames: usize,
    pub rate: u32,
    pub peak: u32,
}
pub fn wav(b: &[u8]) -> Check<Wav> {
    let u32_at = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    if b.len() < 44
        || &b[0..4] != b"RIFF"
        || u32_at(4) as usize != b.len() - 8
        || &b[8..24] != b"WAVEfmt \x10\0\0\0\x01\0\x02\0"
        || &b[32..40] != b"\x04\0\x10\0data"
        || u32_at(40) as usize != b.len() - 44
        || !b.len().is_multiple_of(4)
        || !matches!(u32_at(24), 44100 | 48000)
        || u32_at(28) != 4 * u32_at(24)
    {
        return Err("Expected a complete VELA stereo PCM16 WAV".into());
    }
    let peak = b[44..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes(*b).unsigned_abs() as u32)
        .max()
        .unwrap_or(0);
    Ok(Wav {
        frames: (b.len() - 44) / 4,
        rate: u32_at(24),
        peak,
    })
}
pub(super) type Point = [Q; 2];
pub(super) struct Circle {
    pub pts: Vec<Point>,
    pub times: Vec<Q>,
    pub r: Q,
    pub duration: Option<Q>,
}
pub struct Scene {
    // Whole-scene optimizations still require the strict all-circle decoder.
    // Verification can instead resolve individual circles through the SVG index.
    pub(super) index: Option<std::rc::Rc<super::points::Scene>>,
    pub circles: HashMap<String, Circle>,
    pub scale: Q,
}
fn attr<'a>(n: &'a Node, k: &str) -> Check<&'a str> {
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
pub(super) fn key_times(a: &Node, n: usize) -> Check<Vec<Q>> {
    if !(2..=2049).contains(&n) {
        return Err("Unsupported keyframe count".into());
    }
    let Some(t) = a.attrs.get("keyTimes") else {
        return Ok((0..n).map(|i| int(i) / int(n - 1)).collect());
    };
    let times = t
        .split(';')
        .take(2050)
        .map(|s| coord(s.trim()))
        .collect::<Check<Vec<_>>>()?;
    if times.len() != n
        || !times[0].is_zero()
        || !times[n - 1].is_one()
        || times.windows(2).any(|p| p[0] >= p[1])
    {
        return Err("Expected increasing keyTimes from 0 to 1".into());
    }
    Ok(times)
}
#[derive(Clone, PartialEq)]
pub(super) struct Clock {
    pub begin: Q,
    pub period: Q,
}
impl Clock {
    pub fn read(a: &Node) -> Check<Self> {
        fn seconds(s: &str) -> Check<Q> {
            let n = s
                .strip_suffix("ms")
                .or_else(|| s.strip_suffix('s'))
                .unwrap_or(s);
            if !n
                .bytes()
                .all(|b| b.is_ascii_digit() || b".+-eE".contains(&b))
                || n.ends_with('.')
            {
                return Err("Unsupported SVG clock".into());
            }
            decimal(s)
        }
        let begin = a
            .attrs
            .get("begin")
            .map_or_else(|| Ok(Q::zero()), |v| seconds(v))?;
        let period = seconds(attr(a, "dur")?)?;
        if period <= Q::zero() {
            return Err("Expected positive duration".into());
        }
        Ok(Self { begin, period })
    }
    pub fn repeating(a: &Node) -> Check<Self> {
        if attr(a, "repeatCount")? != "indefinite" {
            return Err("Expected an indefinitely repeating animation".into());
        }
        Self::read(a)
    }
    // None denotes the underlying value before activation, including begin⁻.
    pub fn phase(&self, t: &Q, left: bool) -> Option<Q> {
        if t < &self.begin || left && t == &self.begin {
            return None;
        }
        let u = ((t - &self.begin) % &self.period) / &self.period;
        Some(if left && u.is_zero() { Q::one() } else { u })
    }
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
    let mut period = None;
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
                "calcMode",
                "keyTimes",
                "begin",
            ],
        )?;
        let clock = Clock::repeating(a)?;
        if !clock.begin.is_zero() {
            return Err("Dedicated circle solver requires zero begin".into());
        }
        let d = clock.period;
        if period.replace(d.clone()).is_some_and(|x| x != d) {
            return Err("Incompatible animation durations".into());
        }
        let index = match attr(a, "attributeName")? {
            "cx" => 0,
            "cy" => 1,
            _ => return Err("Only cx and cy may animate".into()),
        };
        if axes[index].len() != 1 {
            return Err("Multiple animations on one axis".into());
        }
        let values = attr(a, "values")?
            .split(';')
            .take(2050)
            .map(|x| coord(x.trim()))
            .collect::<Check<Vec<_>>>()?;
        let grid = key_times(a, values.len())?;
        if times
            .replace(grid.clone())
            .is_some_and(|other| other != grid)
        {
            return Err("Incompatible axis clocks".into());
        }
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
        duration: period,
        times: times.unwrap_or_else(|| vec![Q::zero()]),
    })
}
impl Circle {
    pub(super) fn at(&self, t: &Q, left: bool) -> Check<(Point, usize)> {
        if t.is_negative() || (left && t.is_zero()) {
            return Err("Expected a nonnegative timestamp and a positive left limit".into());
        }
        let u = self.duration.as_ref().map_or_else(Q::zero, |period| {
            let u = (t % period) / period;
            if left && u.is_zero() {
                Q::one()
            } else {
                u
            }
        });
        Ok(self.sample(&u))
    }
    pub(super) fn velocity(&self, t: &Q, left: bool) -> Check<(Point, usize)> {
        let (_, mut i) = self.at(t, left)?;
        let Some(period) = &self.duration else {
            return Ok(([Q::zero(), Q::zero()], 0));
        };
        if left && i > 0 && (&self.times[i] * period == t % period || i == self.times.len() - 1) {
            i -= 1;
        }
        let dt = (&self.times[i + 1] - &self.times[i]) * period;
        Ok((sub(&self.pts[i + 1], &self.pts[i]).map(|v| v / &dt), i))
    }
    pub(super) fn sample(&self, u: &Q) -> (Point, usize) {
        let i = self.times.partition_point(|t| t <= u).saturating_sub(1);
        if i + 1 == self.pts.len() || self.times[i] == *u {
            return (self.pts[i].clone(), i);
        }
        let delta = sub(&self.pts[i + 1], &self.pts[i]);
        let x = (u - &self.times[i]) / (&self.times[i + 1] - &self.times[i]);
        (
            [
                &self.pts[i][0] + &delta[0] * &x,
                &self.pts[i][1] + &delta[1] * x,
            ],
            i,
        )
    }
}
impl Scene {
    pub fn read(bytes: &[u8]) -> Check<Self> {
        if bytes.len() > 4 << 20 {
            return Err("SVG exceeds the verification budget".into());
        }
        let roots = media::read_xml(bytes).map_err(|e| e.message)?;
        let [root] = roots.as_slice() else {
            return Err("Expected an isolated SVG".into());
        };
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
        let mut circles = HashMap::new();
        let mut count = 0;
        for n in &root.children {
            if n.name != "circle" {
                return Err(format!("Unsupported SVG element {}", n.name));
            }
            let c = read_circle(n)?;
            count += c.pts.len();
            if count > 65536 {
                return Err("Too many circle keyframes".into());
            }
            if circles.insert(attr(n, "id")?.to_owned(), c).is_some() {
                return Err("Ambiguous circle id".into());
            }
        }
        Ok(Self {
            circles,
            scale,
            index: None,
        })
    }
    pub fn segments(&self, id: &str) -> Check<usize> {
        Ok(self.get(id)?.pts.len())
    }
    pub fn get(&self, id: &str) -> Check<&Circle> {
        if let Some(scene) = &self.index {
            return scene.circle(id);
        }
        self.circles
            .get(id)
            .ok_or_else(|| format!("Missing circle {id}"))
    }
    // Repeating SMIL uses a half-open period. Calculate the segment and
    // interpolation fraction without converting a timestamp to a float.
    pub fn offset(&self, id: &str, t: &Q, target: &Point, left: bool) -> Check<Sample> {
        let (p, segment) = self.get(id)?.at(t, left)?;
        let diff = sub(&p, target);
        Ok((dot(&diff, &diff), t.clone(), segment))
    }
    pub fn distances(&self, id: &str, other: Option<&str>) -> Check<Extrema> {
        self.relative(id, other, &[Q::zero(), Q::zero()])
    }
    pub(super) fn relative(&self, id: &str, other: Option<&str>, target: &Point) -> Check<Extrema> {
        let a = self.get(id)?;
        let b = other.map(|id| self.get(id)).transpose()?;
        let mut n = a.pts.len();
        if let Some(b) = b {
            if a.duration.is_some()
                && b.duration.is_some()
                && (a.duration != b.duration || a.times != b.times)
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
        let clock = if a.duration.is_some() {
            a
        } else {
            b.unwrap_or(a)
        };
        let time = |i: usize, t: Q| {
            (&clock.times[i] + t * (&clock.times[i + 1] - &clock.times[i]))
                * clock.duration.as_ref().unwrap()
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
        if let Some(end) = &clock.duration {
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
