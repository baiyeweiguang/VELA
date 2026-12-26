//! Decode an instant from the delivered animation, including the side of a reset.
use super::*;
use crate::verify::artifact::key_times;
use std::collections::BTreeMap;

#[derive(Clone, PartialEq)]
pub(super) struct Sample<'a>(pub &'a str, pub &'a str, pub Q, pub Q);
impl<'a> Sample<'a> {
    pub fn constant(s: &'a str) -> Self {
        Self(s, s, Q::zero(), Q::zero())
    }
    pub fn scalar(&self) -> Check<Q> {
        self.component(false)
    }
    pub fn component(&self, rate: bool) -> Check<Q> {
        let number = |s: &str| {
            if s.bytes()
                .all(|c| c.is_ascii_digit() || b"+-.eE".contains(&c))
            {
                decimal(s)
            } else {
                Err("Expected a unitless SVG value".into())
            }
        };
        let x = number(self.0)?;
        let d = number(self.1)? - &x;
        Ok(if rate { d * &self.3 } else { x + d * &self.2 })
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
                | "calcMode"
                | "fill"
                | "id"
        )
    }) || !matches!(get(a, "calcMode"), "" | "linear")
        || !matches!(get(a, "fill"), "" | "remove" | "freeze")
    {
        return Err("Expected linear SVG keyframes".into());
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
    // At a knot use the incident segment on the requested side. A frozen
    // value has zero derivative even when it equals the last keyframe.
    let i = times
        .partition_point(|v| v < &phase || (*v == phase && !(moving && at.1)))
        .saturating_sub(1);
    if i + 1 == values.len() || (!moving && phase == times[i]) || values[i] == values[i + 1] {
        return Ok(Some(Sample::constant(values[i])));
    }
    let span = &times[i + 1] - &times[i];
    Ok(Some(Sample(
        values[i],
        values[i + 1],
        (phase - &times[i]) / &span,
        if moving {
            Q::one() / (span * dur)
        } else {
            Q::zero()
        },
    )))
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
            let supported = match key {
                "cx" | "cy" => matches!(node.name.as_str(), "circle" | "ellipse"),
                "r" => node.name == "circle",
                "rx" | "ry" => matches!(node.name.as_str(), "ellipse" | "rect"),
                "x" | "y" => matches!(node.name.as_str(), "rect" | "use"),
                "width" | "height" => node.name == "rect",
                "x1" | "x2" | "y1" | "y2" => node.name == "line",
                "points" => matches!(node.name.as_str(), "polygon" | "polyline"),
                "d" => node.name == "path",
                "fill" | "stroke" | "fill-opacity" | "stroke-opacity" | "opacity"
                | "stroke-width" | "stroke-dasharray" | "stroke-dashoffset" => true,
                _ => false,
            };
            if a.name != "animate" || !supported {
                return Err(format!("Unsupported animation of {key}"));
            }
            if values
                .insert(
                    key,
                    [
                        sample(a, &times[0], velocity, fuel)?,
                        sample(a, &times[1], velocity, fuel)?,
                    ],
                )
                .is_some()
            {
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
    pub fn num(&self, key: &str, i: usize, rate: bool) -> Check<Q> {
        self.value(key, i, "0").component(rate)
    }
    pub fn unchanged(&self) -> bool {
        self.values.values().all(|[a, b]| a == b)
    }
    pub fn same_geometry(&self) -> bool {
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
