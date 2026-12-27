//! Decode an instant from the delivered animation, including the side of a reset.
use super::*;
use crate::verify::artifact::key_times;
use std::collections::BTreeMap;

#[derive(Clone, PartialEq)]
pub(super) struct Sample<'a> {
    pub from: &'a str,
    pub to: &'a str,
    pub progress: Range,
    pub rate: Range,
    // Equal enclosures alone cannot certify equality. For inexact samples
    // of this attribute, require the same input to the same timing curve.
    phase: Option<Q>,
}
impl<'a> Sample<'a> {
    pub fn constant(s: &'a str) -> Self {
        Self {
            from: s,
            to: s,
            progress: scalar(0),
            rate: scalar(0),
            phase: None,
        }
    }
    pub fn scalar(&self) -> Check<Q> {
        self.component(false)?.singleton().cloned()
    }
    pub fn component(&self, rate: bool) -> Check<Range> {
        let number = |s: &str| {
            if s.bytes()
                .all(|c| c.is_ascii_digit() || b"+-.eE".contains(&c))
            {
                decimal(s)
            } else {
                Err("Expected a unitless SVG value".into())
            }
        };
        let x = number(self.from)?;
        let d = number(self.to)? - &x;
        if rate {
            interpolate(&Q::zero(), &d, &self.rate)
        } else {
            interpolate(&x, &d, &self.progress)
        }
    }
}
fn clock(s: &str) -> Check<Q> {
    let n = s
        .strip_suffix("ms")
        .or_else(|| s.strip_suffix('s'))
        .unwrap_or(s);
    if !n
        .bytes()
        .all(|b| b.is_ascii_digit() || b".+-eE".contains(&b))
    {
        return Err("Unsupported SVG clock".into());
    }
    decimal(s)
}
fn sample<'a>(
    a: &'a Node,
    at: &Instant,
    velocity: bool,
    fuel: &mut usize,
) -> Check<Option<Sample<'a>>> {
    if a.attrs.keys().any(|k| {
        !matches!(
            k.as_str(),
            "attributeName"
                | "values"
                | "from"
                | "to"
                | "begin"
                | "dur"
                | "repeatCount"
                | "keyTimes"
                | "keySplines"
                | "calcMode"
                | "fill"
                | "id"
        )
    }) || !matches!(get(a, "calcMode"), "" | "linear" | "spline")
        || !matches!(get(a, "fill"), "" | "remove" | "freeze")
    {
        return Err("Expected linear or spline SVG keyframes".into());
    }
    let begin = if get(a, "begin").is_empty() {
        Q::zero()
    } else {
        clock(get(a, "begin"))?
    };
    let dur = clock(get(a, "dur"))?;
    if dur <= Q::zero() {
        return Err("Expected a positive duration".into());
    }
    let t = &at.0 - begin;
    if t < Q::zero() || at.1 && t.is_zero() {
        return Ok(None);
    }
    let mut moving = velocity;
    let phase = match get(a, "repeatCount") {
        "indefinite" => at.phase(&t, &dur),
        "" | "1" if t > dur || t == dur && !at.1 => {
            if get(a, "fill") != "freeze" {
                return Ok(None);
            }
            moving = false;
            Q::one()
        }
        "" | "1" => t / &dur,
        _ => return Err("Unsupported repeat count".into()),
    };
    let values = match (
        a.attrs.get("values"),
        a.attrs.get("from"),
        a.attrs.get("to"),
    ) {
        (Some(v), None, None) => v.split(';').map(str::trim).take(2050).collect::<Vec<_>>(),
        (None, Some(x), Some(y)) => vec![x.trim(), y.trim()],
        _ => return Err("Expected values or from/to".into()),
    };
    charge(fuel, values.len())?;
    let times = key_times(a, values.len())?;
    let curves = spline::read(a, values.len())?;
    // At a knot use the incident segment on the requested side. A frozen
    // value has zero derivative even when it equals the last keyframe.
    let i = times
        .partition_point(|v| v < &phase || (*v == phase && !(moving && at.1)))
        .saturating_sub(1);
    if i + 1 == values.len() || (!moving && phase == times[i]) || values[i] == values[i + 1] {
        return Ok(Some(Sample::constant(values[i])));
    }
    let span = &times[i + 1] - &times[i];
    let (progress, rate) =
        spline::progress(curves.get(i), (&phase - &times[i]) / &span, moving, fuel)?;
    let rate = if moving {
        rate.op("/", &Range::point(span * dur))?
    } else {
        rate
    };
    let phase = (progress.lo != progress.hi || rate.lo != rate.hi).then_some(phase);
    Ok(Some(Sample {
        from: values[i],
        to: values[i + 1],
        progress,
        rate,
        phase,
    }))
}

pub(in crate::verify::points) struct Frame<'a> {
    pub node: &'a Node,
    values: BTreeMap<&'a str, [Option<Sample<'a>>; 2]>,
}
impl<'a> Frame<'a> {
    pub(super) fn supported(node: &Node) -> Check<()> {
        if let Some(key) = node.attrs.keys().find(|k| {
            matches!(
                k.as_str(),
                "filter"
                    | "mask"
                    | "marker-start"
                    | "marker-mid"
                    | "marker-end"
                    | "class"
                    | "style"
                    | "vector-effect"
                    | "color-interpolation"
                    | "transform-origin"
                    | "transform-box"
            )
        }) {
            return Err(format!("Unsupported {key} on {}", node.name));
        }
        Ok(())
    }
    pub fn read(
        node: &'a Node,
        times: &[Instant; 2],
        velocity: bool,
        fuel: &mut usize,
    ) -> Check<Self> {
        Self::supported(node)?;
        let mut values = BTreeMap::new();
        for a in &node.children {
            if a.name == "animateTransform" {
                continue;
            }
            let key = get(a, "attributeName");
            let paint = matches!(
                key,
                "fill"
                    | "stroke"
                    | "fill-opacity"
                    | "stroke-opacity"
                    | "opacity"
                    | "stroke-width"
                    | "stroke-dasharray"
                    | "stroke-dashoffset"
            );
            let supported = match key {
                "cx" | "cy" => matches!(node.name.as_str(), "circle" | "ellipse"),
                "r" => node.name == "circle",
                "rx" | "ry" => matches!(node.name.as_str(), "ellipse" | "rect"),
                "x" | "y" => matches!(node.name.as_str(), "rect" | "use"),
                "width" | "height" => node.name == "rect",
                "x1" | "x2" | "y1" | "y2" => node.name == "line",
                "points" => matches!(node.name.as_str(), "polygon" | "polyline"),
                "d" => node.name == "path",
                _ => paint,
            };
            if a.name != "animate" || !supported {
                return Err(format!("Unsupported animation of {key}"));
            }
            if paint && velocity {
                continue;
            }
            let pair = [
                sample(a, &times[0], velocity, fuel)?,
                sample(a, &times[1], velocity, fuel)?,
            ];
            if paint && pair.iter().flatten().any(|s| s.phase.is_some()) {
                return Err("Inconclusive spline paint interpolation".into());
            }
            if values.insert(key, pair).is_some() {
                return Err(format!("Multiple animations of {key}"));
            }
        }
        Ok(Self { node, values })
    }
    pub(super) fn value(&self, key: &str, i: usize, default: &'a str) -> Sample<'a> {
        self.values
            .get(key)
            .and_then(|pair| pair[i].clone())
            .unwrap_or_else(|| {
                Sample::constant(self.node.attrs.get(key).map_or(default, |v| v.as_str()))
            })
    }
    pub fn active(&self, key: &str, i: usize) -> bool {
        self.node.attrs.contains_key(key) || self.values.get(key).is_some_and(|p| p[i].is_some())
    }
    pub fn has(&self, key: &str) -> bool {
        self.values.contains_key(key) || self.node.attrs.contains_key(key)
    }
    pub fn num(&self, key: &str, i: usize, rate: bool) -> Check<Range> {
        self.value(key, i, "0").component(rate)
    }
    pub fn unchanged(&self) -> bool {
        self.values.values().all(|[a, b]| a == b)
    }
    pub fn same_geometry(&self, opposite_sides: bool) -> bool {
        // Used radii are clipped to half the side length. The two one-sided
        // derivatives at the clamp can differ even for identical raw samples.
        if opposite_sides
            && self.node.name == "rect"
            && (self.has("rx") || self.has("ry"))
            && self
                .values
                .keys()
                .any(|k| matches!(*k, "width" | "height" | "rx" | "ry"))
        {
            return false;
        }
        self.values.keys().all(|k| {
            matches!(
                *k,
                "opacity"
                    | "fill"
                    | "stroke"
                    | "fill-opacity"
                    | "stroke-opacity"
                    | "stroke-width"
                    | "stroke-dasharray"
                    | "stroke-dashoffset"
            ) || self.value(k, 0, "") == self.value(k, 1, "")
        })
    }
}
