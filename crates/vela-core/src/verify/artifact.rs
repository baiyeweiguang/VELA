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
    pub r: Q,
    pub duration: Option<Q>,
}
pub struct Scene {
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
fn coord(s: &str) -> Check<Q> {
    if !s
        .bytes()
        .all(|c| c.is_ascii_digit() || b".+-eE".contains(&c))
    {
        return Err("Expected unitless SVG coordinates".into());
    }
    decimal(s)
}
fn read_circle(n: &Node) -> Check<Circle> {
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
    let mut duration = None;
    for a in &n.children {
        if a.name != "animate" || !a.children.is_empty() {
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
        if a.attrs.get("calcMode").is_some_and(|x| x != "linear")
            || a.attrs
                .get("begin")
                .is_some_and(|x| !matches!(x.as_str(), "0" | "0s" | "0ms"))
            || attr(a, "repeatCount")? != "indefinite"
        {
            return Err("Expected a repeating linear animation beginning at zero".into());
        }
        let dur = attr(a, "dur")?;
        let secs = dur
            .strip_suffix("ms")
            .or_else(|| dur.strip_suffix('s'))
            .unwrap_or(dur);
        if !secs.bytes().all(|c| c.is_ascii_digit() || c == b'.') {
            return Err("Expected a decimal duration in s or ms".into());
        }
        let d = decimal(dur)?;
        if d <= Q::zero() || duration.replace(d.clone()).is_some_and(|x| x != d) {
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
        if !(2..=2049).contains(&values.len()) {
            return Err("Unsupported keyframe count".into());
        }
        if let Some(t) = a.attrs.get("keyTimes") {
            let times = t
                .split(';')
                .take(2050)
                .map(|x| coord(x.trim()))
                .collect::<Check<Vec<_>>>()?;
            if times.len() != values.len()
                || times
                    .iter()
                    .enumerate()
                    .any(|(i, t)| t * int(times.len() - 1) != int(i))
            {
                return Err("Key times must be uniform".into());
            }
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
        duration,
    })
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
        Ok(Self { circles, scale })
    }
    pub fn segments(&self, id: &str) -> Check<usize> {
        Ok(self.get(id)?.pts.len())
    }
    pub fn get(&self, id: &str) -> Check<&Circle> {
        self.circles
            .get(id)
            .ok_or_else(|| format!("Missing circle {id}"))
    }
    // Repeating SMIL uses a half-open period. Calculate the segment and
    // interpolation fraction without converting a timestamp to a float.
    pub fn offset(&self, id: &str, t: &Q, target: &Point) -> Check<Sample> {
        if t.is_negative() {
            return Err("Expected a nonnegative timestamp".into());
        }
        let c = self.get(id)?;
        let (p, segment) = if let Some(period) = &c.duration {
            let u = (t % period) * int(c.pts.len() - 1) / period;
            let i = u.to_integer().to_usize().ok_or("Invalid time index")?;
            let delta = sub(&c.pts[i + 1], &c.pts[i]);
            let x = u - int(i);
            (
                [&c.pts[i][0] + &delta[0] * &x, &c.pts[i][1] + &delta[1] * x],
                i,
            )
        } else {
            (c.pts[0].clone(), 0)
        };
        let diff = sub(&p, target);
        Ok((dot(&diff, &diff), t.clone(), segment))
    }
    pub fn distances(&self, id: &str, other: Option<&str>) -> Check<Extrema> {
        let a = self.get(id)?;
        let b = other.map(|id| self.get(id)).transpose()?;
        let mut n = a.pts.len();
        if let Some(b) = b {
            if a.duration.is_some()
                && b.duration.is_some()
                && (a.duration != b.duration || n != b.pts.len())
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
                p.clone()
            }
        };
        let origin = delta(0);
        let init = (dot(&origin, &origin), Q::zero(), 0);
        let mut out = Extrema {
            min: init.clone(),
            max: init,
            radii: b.map_or_else(Q::zero, |b| &a.r + &b.r),
        };
        let step = a
            .duration
            .as_ref()
            .or(b.and_then(|b| b.duration.as_ref()))
            .map_or_else(Q::zero, |t| t / int(n - 1));
        for i in 0..n - 1 {
            let p = delta(i);
            let d = sub(&delta(i + 1), &p);
            let length = dot(&d, &d);
            let u = if length.is_zero() {
                Q::zero()
            } else {
                (-dot(&p, &d) / length).clamp(Q::zero(), Q::one())
            };
            for t in [Q::zero(), u, Q::one()] {
                let v = [&p[0] + &d[0] * &t, &p[1] + &d[1] * &t];
                let q = dot(&v, &v);
                if q < out.min.0 {
                    out.min = (q, (int(i) + t) * &step, i)
                } else if q > out.max.0 {
                    out.max = (q, (int(i) + t) * &step, i)
                }
            }
        }
        Ok(out)
    }
}
use num_traits::Signed;
fn dot(a: &Point, b: &Point) -> Q {
    &a[0] * &b[0] + &a[1] * &b[1]
}
fn sub(a: &Point, b: &Point) -> Point {
    [&a[0] - &b[0], &a[1] - &b[1]]
}
pub type Sample = (Q, Q, usize);
pub struct Extrema {
    min: Sample,
    max: Sample,
    radii: Q,
}
impl Extrema {
    // Display only. The actual verdict compares rational squares below.
    pub fn approx_radial_error(&self, r: &Q) -> Option<f64> {
        let r = r.to_f64()?;
        let lo = self.min.0.to_f64()?.sqrt();
        let hi = self.max.0.to_f64()?.sqrt();
        let err = (hi - r).abs().max((r - lo).abs());
        err.is_finite().then_some(err)
    }
    pub fn radial(&self, r: &Q, e: &Q) -> Check<Option<&Sample>> {
        if r.is_negative() || e.is_negative() {
            return Err("Expected nonnegative radius and tolerance".into());
        }
        if r > e && self.min.0 < (r - e).pow(2) {
            Ok(Some(&self.min))
        } else if self.max.0 > (r + e).pow(2) {
            Ok(Some(&self.max))
        } else {
            Ok(None)
        }
    }
    pub fn collision(&self, gap: &Q) -> Check<Option<&Sample>> {
        if gap.is_negative() {
            return Err("Expected a nonnegative gap".into());
        }
        Ok((self.min.0 <= (&self.radii + gap).pow(2)).then_some(&self.min))
    }
}
pub fn evidence((q, t, i): &Sample) -> serde_json::Value {
    serde_json::json!({"segment":i,"time_seconds":t.to_f64(),"time":t.to_string(),"squared_distance":q.to_string(),"distance_approx":q.to_f64().map(f64::sqrt)})
}
