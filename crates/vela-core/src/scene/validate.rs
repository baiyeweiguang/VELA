//! Check public IR at the boundary before it reaches a backend.
use super::*;
fn invalid(at: usize, message: &str) -> Error {
    Error::new("E_SCENE", message, at)
}

fn finite(nums: &[f64]) -> bool {
    nums.iter().all(|n| n.is_finite())
}
fn paint(p: &Paint, at: usize) -> Result<()> {
    let (stops, xf, valid) = match p {
        Paint::Solid(_) => return Ok(()),
        Paint::Gradient(g) => match g.as_ref() {
            crate::scene::Gradient::Linear {
                start,
                end,
                stops,
                transform,
            } => (
                stops,
                transform,
                finite(start) && finite(end) && start != end,
            ),
            crate::scene::Gradient::Radial {
                center,
                radius,
                focal,
                stops,
                transform,
            } => (
                stops,
                transform,
                finite(center) && finite(focal) && radius.is_finite() && *radius > 0.,
            ),
        },
    };
    if !valid
        || !finite(xf)
        || stops.len() < 2
        || stops.iter().any(|(v, _)| !(0.0..=1.0).contains(v))
        || stops.windows(2).any(|w| w[0].0 > w[1].0)
    {
        return Err(invalid(at, "Invalid gradient coordinates or stop order"));
    }
    Ok(())
}
impl Scene {
    pub fn validate(&self) -> Result<()> {
        if !finite(&self.size) || self.size.iter().any(|v| *v <= 0.) {
            return Err(invalid(0, "Scene dimensions must be positive and finite"));
        }
        // Column pages can only be sealed by the typed evaluator. Each write
        // already checked its numeric geometry and material in source order.
        if self.nodes.columns().is_some() && self.nodes.len() <= 1_000_000 {
            return Ok(());
        }
        fn walk(nodes: &SceneNodes, depth: usize, budget: &mut usize) -> Result<()> {
            if depth > 128 || nodes.len() > *budget {
                return Err(Error::new(
                    "E_MEMORY_BUDGET",
                    "Scene exceeds nesting or instance limit",
                    nodes.first().map_or(0, |n| n.origin),
                ));
            }
            *budget -= nodes.len();
            for n in nodes.authored() {
                let at = n.origin;
                if !finite(&n.transform) || !(0.0..=1.0).contains(&n.opacity) {
                    return Err(invalid(at, "Invalid transform or opacity"));
                }
                if let Some(clip) = &n.clip {
                    clip.validate(at)?;
                }
                match &n.kind {
                    NodeKind::Vector(layer)
                        if !matches!(layer.markup, VectorMarkup::Document(_)) =>
                    {
                        ()
                    }
                    NodeKind::Vector(_) => {
                        if depth != 0
                            || nodes.len() != 1
                            || n.transform != IDENTITY
                            || n.clip.is_some()
                            || n.opacity != 1.
                        {
                            return Err(invalid(
                                n.origin,
                                "A document layer must be the scene root",
                            ));
                        }
                    }
                    NodeKind::Group(children) => walk(children, depth + 1, budget)?,
                    NodeKind::Draw {
                        geometry,
                        fill,
                        stroke,
                        ..
                    } => {
                        geometry.validate(at)?;
                        if let Some(p) = fill {
                            paint(p, at)?
                        }
                        if let Some(s) = stroke {
                            if !finite(&[s.width, s.miter_limit, s.dash_offset])
                                || s.width < 0.
                                || s.miter_limit < 1.
                                || !finite(&s.dash)
                                || s.dash.iter().any(|v| *v < 0.)
                                || (!s.dash.is_empty() && s.dash.iter().all(|v| *v == 0.))
                            {
                                return Err(invalid(
                                    at,
                                    "Invalid stroke width, miter limit or dash pattern",
                                ));
                            }
                            paint(&s.paint, at)?;
                        }
                    }
                }
            }
            Ok(())
        }
        walk(&self.nodes, 0, &mut 1_000_000)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed_geometry_is_located() {
        for shape in [
            Geometry::Path(Arc::from([Verb::Close])),
            Geometry::Rect(0., 0., -1., 1.),
            Geometry::Circle(f64::NAN, 2., 3.),
        ] {
            assert_eq!(shape.validate(10).unwrap_err().origin, 10);
        }
    }
    #[test]
    fn checked_bounds() {
        let mut spec = FrameSpec {
            at: Time(1, 3),
            viewport_px: [64; 2],
            roi_px: None,
        };
        for r in [[60, 60, 16, 16], [u32::MAX, 0, 2, 1], [0, 0, 0, 1]] {
            spec.roi_px = Some(r);
            assert_eq!(spec.region().unwrap_err().code, "E_REGION");
        }
        spec.at = Time(5, 0);
        assert_eq!(spec.region().unwrap_err().code, "E_TIME");
    }
}
