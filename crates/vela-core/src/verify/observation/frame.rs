use super::*;
use std::collections::BTreeMap;
pub(in crate::verify) struct Frame<'a> {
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
    pub fn unchanged_paint_inputs(&self, fuel: &mut usize) -> Check<bool> {
        for (&key, [a, b]) in &self.values {
            if a != b && (key != "stroke-dashoffset" || !paint::dash::unchanged(self, fuel)?) {
                return Ok(false);
            }
        }
        Ok(true)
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
