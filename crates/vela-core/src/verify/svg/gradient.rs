//! A static SVG gradient can vary in colour without changing its painted
//! region. Distinguish nonzero paint from opaque occlusion.
use super::*;
use crate::verify::artifact::coord;
use num_traits::Zero;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::verify) enum Coverage {
    Empty,
    Full,
    Partial,
}

#[derive(Clone)]
pub(in crate::verify) struct Gradient {
    pub chain: std::rc::Rc<[usize]>,
    pub singular: Option<usize>,
    coverage: [Coverage; 2],
    pub object_box: bool,
}

impl Gradient {
    pub fn coverage(&self, opaque: bool) -> Coverage {
        self.coverage[usize::from(opaque)]
    }
}

fn stop_coverage(stop: &Node, opaque: bool) -> Coverage {
    use Coverage::*;
    let mut positive = true;
    if let Some(value) = stop.attrs.get("stop-opacity") {
        let s = value.trim();
        let full = int(if s.ends_with('%') { 100 } else { 1 });
        match coord(s.strip_suffix('%').unwrap_or(s)) {
            Ok(a) if a <= Q::zero() || opaque && a < full => return Empty,
            Ok(_) => (),
            Err(_) => positive = false,
        }
    }
    let color = stop.attrs.get("stop-color").map_or("black", |s| s.trim());
    if !color.eq_ignore_ascii_case("none") {
        if let Ok(c) = crate::verify::observation::paint::color(color) {
            if c[3].is_zero() || opaque && c[3] < int(1) {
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
    pub(in crate::verify) fn static_gradient(
        &self,
        paint: &str,
        fuel: &mut usize,
    ) -> Check<Gradient> {
        let resolve = |id: &str| {
            self.ids
                .get(id)
                .copied()
                .ok_or_else(|| format!("Unresolved SVG gradient #{id}"))
        };
        let start = resolve(reference(paint)?)?;
        charge(fuel, 1)?;
        if let Some(result) = self.gradients.borrow().get(&start) {
            return Ok(result.clone());
        }
        let mut index = start;
        let mut seen = Vec::new();
        let mut object_box = None;
        let mut transform = None;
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
            // Each attribute inherits independently from its nearest definition.
            transform = transform.or_else(|| n.attrs.get("gradientTransform").map(|s| (index, s)));
            if let Some(units) = n.attrs.get("gradientUnits") {
                object_box.get_or_insert(match units.as_str() {
                    "userSpaceOnUse" => false,
                    "objectBoundingBox" => true,
                    _ => return Err("Unsupported SVG gradient units".into()),
                });
            }
            let mut local: Option<[Coverage; 2]> = None;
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
                local = Some(std::array::from_fn(|i| {
                    let next = stop_coverage(&stop.node, i == 1);
                    if local.is_some_and(|prev| prev[i] != next) {
                        Coverage::Partial
                    } else {
                        next
                    }
                }));
            }
            coverage = coverage.or(local);
            let Some(href) = href(n) else {
                break;
            };
            index = resolve(
                href.strip_prefix('#')
                    .ok_or("Expected a local SVG gradient href")?,
            )?;
        }
        let mut singular_at = None;
        if let Some((owner, transform)) = transform {
            let invalid = |reason: String| {
                format!(
                    "#{} gradientTransform={transform:?}: {reason}",
                    get(&self.elements[owner].node, "id")
                )
            };
            // A product is invertible iff each factor is. Avoid approximating
            // a determinant for rotations or composing a long matrix chain.
            for track in static_tracks(transform).map_err(invalid)? {
                charge(fuel, 1)?;
                let v = &track.keys[0].1;
                let singular = match track.kind {
                    Kind::Scale => v.iter().any(Q::is_zero),
                    Kind::Matrix => &v[0] * &v[3] == &v[1] * &v[2],
                    Kind::SkewX | Kind::SkewY => {
                        skew_angle(&v[0]).map_err(invalid)?;
                        false
                    }
                    Kind::Translate | Kind::Rotate => false,
                };
                if singular {
                    singular_at = Some(owner);
                    break;
                }
            }
        }
        let result = Gradient {
            chain: seen.into(),
            singular: singular_at,
            // A singular paint transform has no inverse for sampling, so the
            // affected fill or stroke contributes no paint (including occlusion).
            coverage: if singular_at.is_some() {
                [Coverage::Empty; 2]
            } else {
                coverage.unwrap_or([Coverage::Empty; 2])
            },
            object_box: object_box.unwrap_or(true),
        };
        self.gradients.borrow_mut().insert(start, result.clone());
        Ok(result)
    }
}
