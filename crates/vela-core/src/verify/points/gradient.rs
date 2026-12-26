//! A static SVG gradient can vary in colour without changing its painted
//! region. Only zero alpha matters. Mixed alpha gives an outer bound.
use super::*;
use crate::verify::artifact::coord;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Coverage {
    Empty,
    Full,
    Partial,
}

#[derive(Clone, Copy)]
pub(super) struct Gradient {
    pub coverage: Coverage,
    pub object_box: bool,
}

fn stop_coverage(stop: &Node) -> Coverage {
    use Coverage::*;
    let mut positive = true;
    if let Some(value) = stop.attrs.get("stop-opacity") {
        let s = value.trim();
        // Only the sign matters, for fractions as well as percentages.
        match coord(s.strip_suffix('%').unwrap_or(s)) {
            Ok(a) if a <= Q::zero() => return Empty,
            Ok(_) => (),
            Err(_) => positive = false,
        }
    }
    let color = stop.attrs.get("stop-color").map_or("black", |s| s.trim());
    if !color.eq_ignore_ascii_case("none") {
        if let Ok(c) = state::paint::color(color) {
            if c[3].is_zero() {
                return Empty;
            }
            if positive {
                return Full;
            }
        }
    }
    Partial
}

impl Scene {
    // Resolve the nearest explicit stop list and gradientUnits. Validate
    // the entire local href chain even when a child overrides the stops.
    pub(super) fn static_gradient(&self, paint: &str, fuel: &mut usize) -> Check<Gradient> {
        let resolve = |id: &str| {
            self.ids
                .get(id)
                .copied()
                .ok_or_else(|| format!("Unresolved SVG gradient #{id}"))
        };
        let start = resolve(reference(paint)?)?;
        charge(fuel, 1)?;
        if let Some(result) = self.gradients.borrow().get(&start) {
            return Ok(*result);
        }
        let mut index = start;
        let mut seen = Vec::new();
        let mut object_box = None;
        let mut coverage = None;
        loop {
            if seen.len() >= 32 || seen.contains(&index) {
                return Err("Cyclic or too deeply nested SVG gradient".into());
            }
            seen.push(index);
            let e = &self.elements[index];
            let n = &e.node;
            charge(fuel, 1 + e.children.len())?;
            if !matches!(n.name.as_str(), "linearGradient" | "radialGradient") {
                return Err("Expected a local linear or radial gradient".into());
            }
            if !n.children.is_empty()
                || n.attrs.contains_key("style")
                || n.attrs.contains_key("class")
            {
                return Err("Unsupported animated or styled SVG gradient".into());
            }
            if let Some(units) = n.attrs.get("gradientUnits") {
                object_box.get_or_insert(match units.as_str() {
                    "userSpaceOnUse" => false,
                    "objectBoundingBox" => true,
                    _ => return Err("Unsupported SVG gradient units".into()),
                });
            }
            let mut local = None;
            for &i in &e.children {
                let stop = &self.elements[i];
                if stop.node.name != "stop"
                    || !stop.node.children.is_empty()
                    || !stop.children.is_empty()
                    || stop.node.attrs.contains_key("style")
                    || stop.node.attrs.contains_key("class")
                {
                    return Err("Unsupported animated or styled SVG gradient stop".into());
                }
                let next = stop_coverage(&stop.node);
                local = Some(match local {
                    Some(prev) if prev != next => Coverage::Partial,
                    _ => next,
                });
            }
            coverage = coverage.or(local);
            let Some(href) = n.attrs.get("href").or_else(|| n.attrs.get("xlink:href")) else {
                break;
            };
            index = resolve(
                href.strip_prefix('#')
                    .ok_or("Expected a local SVG gradient href")?,
            )?;
        }
        let result = Gradient {
            coverage: coverage.unwrap_or(Coverage::Empty),
            object_box: object_box.unwrap_or(true),
        };
        self.gradients.borrow_mut().insert(start, result);
        Ok(result)
    }
}
