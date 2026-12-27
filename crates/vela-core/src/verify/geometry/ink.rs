//! Resolve inherited fill and stroke, then record which parts of the
//! resulting geometry still witness actual painted points.
use super::*;
use crate::verify::artifact::coord;
// No enclosed area exists if the entire control polygon is collinear.
pub(in crate::verify) fn unfilled(p: &Part, n: &Node) -> bool {
    if !matches!(n.name.as_str(), "path" | "polygon" | "polyline") || p.compound > 1 {
        return false;
    }
    if p.points.len() < 3 {
        return true;
    }
    if p.moving() {
        return false;
    }
    let point = |q: &Point| q.each_ref().map(|v| v.lo.clone());
    let a = point(&p.points[0]);
    let Some(b) = p.points.iter().map(point).find(|b| *b != a) else {
        return true;
    };
    p.points.iter().all(|q| cross(&a, &b, &point(q)).is_zero())
}

// A nonzero signed area guarantees some nonzero winding. An interval
// containing zero may instead describe a collapsing or retraced contour.
// Keep its outer bounds, but don't use it as evidence of occupied paint.
pub(in crate::verify) fn uncertain_area(p: &Part, n: &Node, fuel: &mut usize) -> Check<bool> {
    if !matches!(n.name.as_str(), "path" | "polygon" | "polyline")
        || p.compound != 1
        || !p.degrees.is_empty()
        || p.points.len() < 3
    {
        return Ok(false);
    }
    charge(fuel, p.points.len())?;
    let origin = &p.points[0];
    let mut area = scalar(0);
    let offset = |pt: &Point| -> Check<Point> {
        Ok([pt[0].op("-", &origin[0])?, pt[1].op("-", &origin[1])?])
    };
    let mut a = offset(&p.points[1])?;
    for pt in &p.points[2..] {
        let b = offset(pt)?;
        let term = a[0].op("*", &b[1])?.op("-", &a[1].op("*", &b[0])?)?;
        area = area.op("+", &term)?;
        a = b;
    }
    Ok(area.lo <= int(0) && area.hi >= int(0))
}

#[derive(PartialEq, Clone, Copy)]
pub(in crate::verify) enum PaintKind {
    Painted,
    Visible,
    Opaque,
}

impl Scene {
    pub(in crate::verify) fn paint(
        &self,
        p: &mut Part,
        n: &Node,
        path: &[&Element],
        kind: PaintKind,
        fuel: &mut usize,
        trace: &mut Trace,
    ) -> Check<bool> {
        use gradient::Coverage::{self, Empty, Full, Partial};
        let opaque = kind == PaintKind::Opaque;
        let style = |k: &str, default: &str| inherited(path, k).unwrap_or(default).to_owned();
        for e in path {
            let n = &e.node;
            if [
                "filter",
                "style",
                "class",
                "mask",
                "marker",
                "marker-start",
                "marker-mid",
                "marker-end",
                "vector-effect",
            ]
            .iter()
            .any(|k| n.attrs.contains_key(*k))
                || n.children.iter().any(|a| {
                    if kind != PaintKind::Painted && get(a, "attributeName") == "opacity" {
                        return false;
                    }
                    matches!(
                        get(a, "attributeName"),
                        "fill"
                            | "fill-opacity"
                            | "stroke-opacity"
                            | "display"
                            | "visibility"
                            | "stroke"
                            | "opacity"
                            | "stroke-width"
                            | "stroke-dasharray"
                            | "stroke-dashoffset"
                    )
                })
            {
                return Err("Unsupported paint effect or animation".into());
            }
            if get(n, "display") == "none"
                || kind == PaintKind::Painted
                    && n.attrs
                        .get("opacity")
                        .map(|v| coord(v))
                        .transpose()?
                        .is_some_and(|v| v <= int(0))
            {
                return Ok(false);
            }
        }
        if style("fill-rule", "nonzero") != "nonzero"
            && matches!(n.name.as_str(), "path" | "polygon" | "polyline")
        {
            return Err("Expected nonzero winding for painted contours".into());
        }
        if style("visibility", "visible") != "visible" {
            return Err("Unsupported visibility".into());
        }
        let mut painted = |key: &str, default: &str| -> Check<Coverage> {
            let alpha = coord(&style(&format!("{key}-opacity"), "1"))?;
            if alpha <= int(0) || opaque && alpha < int(1) {
                return Ok(Empty);
            }
            let value = style(key, default);
            if value.trim_start().starts_with("url(") {
                // An arbitrary local pattern may have holes. Its support is
                // still bounded by the painted shape, even when it tiles.
                if kind != PaintKind::Painted
                    && self
                        .ids
                        .get(reference(&value)?)
                        .is_some_and(|&i| self.elements[i].node.name == "pattern")
                {
                    return Ok(Partial);
                }
                if self.static_pattern(&value, fuel)?.is_some() {
                    return Ok(Partial);
                }
                let gradient = self.static_gradient(&value, fuel)?;
                if let Some(index) = gradient.singular {
                    let definition = &self.elements[index].node;
                    let id = get(definition, "id");
                    if opaque {
                        return Ok(Empty);
                    }
                    trace.empty_paint = Some(serde_json::json!({
                        "attribute":key, "paint":value, "definition":id,
                        "gradientTransform":get(definition, "gradientTransform"),
                        "reason":"Non-invertible gradientTransform", "determinant":0
                    }));
                    return Ok(Empty);
                }
                // Bounding-box units need two nonzero extents. A stroke
                // alone does not give a horizontal line a geometric height.
                if gradient.object_box
                    && gradient.coverage(opaque) == Full
                    && matches!(n.name.as_str(), "line" | "path" | "polyline" | "polygon")
                    && (0..2).any(|i| {
                        p.points[1..]
                            .iter()
                            .all(|q| q[i].lo <= p.points[0][i].hi && q[i].hi >= p.points[0][i].lo)
                    })
                {
                    return Ok(Partial);
                }
                return Ok(gradient.coverage(opaque));
            }
            let alpha = &crate::verify::observation::paint::color(&value)?[3];
            Ok(if alpha.is_zero() || opaque && *alpha < int(1) {
                Empty
            } else {
                Full
            })
        };
        let interior = if n.name == "line" || (p.arc.is_none() && unfilled(p, n)) {
            Empty
        } else {
            painted("fill", "black")?
        };
        let outline = painted("stroke", "none")?;
        let fill = interior != Empty;
        let stroke = if outline != Empty {
            coord(&style("stroke-width", "1"))?
        } else {
            int(0)
        };
        if stroke.is_negative() {
            return Err("Negative stroke width".into());
        }
        if p.arc.is_some() {
            if fill
                || outline == Partial
                || style("stroke-linecap", "butt") != "round"
                || style("stroke-dasharray", "none") != "none"
            {
                return Err("Expected an unfilled circular arc with a solid round stroke".into());
            }
            p.radius += &stroke / int(2);
            return Ok(!stroke.is_zero());
        }
        let interior = if fill && stroke.is_zero() && uncertain_area(p, n, fuel)? {
            Partial
        } else {
            interior
        };
        p.evidence.witness = match (interior, n.name.as_str()) {
            (Full, "polygon" | "polyline" | "path") if p.compound == 1 => Witness::FilledPath,
            (Full, "ellipse" | "circle") if p.evidence.outer && p.points.len() == 4 => {
                Witness::FilledEllipse
            }
            _ => Witness::None,
        };
        let closed = p.closed;
        let exact_rect = n.name == "rect" && !p.evidence.outer && !p.moving();
        if fill {
            p.closed = true
        } else if n.name != "line" {
            p.evidence.outer = true;
            p.evidence.boundary = false;
        }
        if matches!(n.name.as_str(), "polygon" | "polyline" | "path") && p.evidence.outer {
            p.evidence.boundary = false;
            p.evidence.uncertain_paint = true;
        }
        if !stroke.is_zero() {
            if kind != PaintKind::Opaque && style("stroke-dasharray", "none") != "none" {
                return Err("Dashed painted region".into());
            }
            let r = &stroke / int(2);
            match n.name.as_str() {
                "circle" | "ellipse" => p.radius += r,
                "rect" if !p.radius.is_zero() || style("stroke-linejoin", "miter") == "round" => {
                    p.radius += r
                }
                "rect" if style("stroke-linejoin", "miter") == "miter" => {
                    if coord(&style("stroke-miterlimit", "4"))? < int(2) {
                        return Err("Short miter limit".into());
                    }
                    if !fill && exact_rect && outline == Full {
                        p.evidence.stroke_inset = Some(Box::new(std::array::from_fn(|i| {
                            &stroke / (&p.points[2][i].lo - &p.points[0][i].lo + &stroke)
                        })));
                    }
                    for (i, pt) in p.points.iter_mut().enumerate() {
                        let d = Range::point(r.clone());
                        pt[0] = pt[0].op(if i == 0 || i == 3 { "-" } else { "+" }, &d)?;
                        pt[1] = pt[1].op(if i < 2 { "-" } else { "+" }, &d)?;
                    }
                }
                "line" if style("stroke-linecap", "butt") == "round" => p.radius = r,
                "line" if style("stroke-linecap", "butt") == "butt" && p.fixed() => {
                    let [a, b] = p.points.as_slice() else {
                        unreachable!()
                    };
                    let (a, b) = (exact(a)?, exact(b)?);
                    let v = sub(&b, &a);
                    let len = Range::point(dot(&v, &v)).sqrt()?;
                    if len.lo.is_zero() {
                        return Ok(false);
                    }
                    if len.lo != len.hi {
                        p.radius = r;
                        p.evidence.outer = true;
                        p.evidence.boundary = false;
                        p.evidence.uncertain_paint = outline == Partial;
                        return Ok(true);
                    }
                    let d = [-&v[1] * &r / len.singleton()?, &v[0] * r / len.singleton()?];
                    p.points = [(&a, 1), (&b, 1), (&b, -1), (&a, -1)]
                        .map(|(v, s)| std::array::from_fn(|i| Range::point(&v[i] + &d[i] * int(s))))
                        .into();
                    p.closed = true;
                }
                "path" | "polygon" | "polyline" | "line" | "rect" => {
                    // A round/bevel join stays in the pen disk. A miter can
                    // reach the miter limit. A square cap fits in sqrt(2) r.
                    let join = style("stroke-linejoin", "miter");
                    let cap = style("stroke-linecap", "butt");
                    let mut factor = match join.as_str() {
                        _ if n.name == "line" => int(1),
                        "round" | "bevel" => int(1),
                        "miter" => {
                            let limit = coord(&style("stroke-miterlimit", "4"))?;
                            if limit < int(1) {
                                return Err("Invalid stroke miter limit".into());
                            }
                            limit
                        }
                        _ => return Err("Unsupported stroke join".into()),
                    };
                    match cap.as_str() {
                        "butt" | "round" => (),
                        "square" => factor = factor.max(scalar(2).sqrt()?.hi),
                        _ => return Err("Unsupported stroke cap".into()),
                    }
                    p.radius += r * factor;
                    p.evidence.outer = true;
                    // A nonzero round stroke contains a pen disk at each
                    // point of its centreline. Other joins give outer bounds.
                    let nonzero = p.points[1..].iter().any(|pt| {
                        pt.iter()
                            .zip(&p.points[0])
                            .any(|(x, y)| x.hi < y.lo || y.hi < x.lo)
                    });
                    p.evidence.boundary =
                        nonzero && join == "round" && (closed || cap == "round") && p.compound == 1;
                    p.evidence.uncertain_paint = !nonzero;
                }
                _ => return Err("Unsupported stroke join or cap".into()),
            }
        }
        // Separate open subpaths with round caps contain each of their
        // centreline points. Winding cancellation does not affect a stroke.
        if !fill
            && !stroke.is_zero()
            && outline == Full
            && n.name == "path"
            && style("stroke-linecap", "butt") == "round"
            && style("stroke-linejoin", "miter") == "round"
            && p.points.iter().any(|pt| {
                pt.iter()
                    .zip(&p.points[0])
                    .any(|(x, y)| x.lo > y.hi || x.hi < y.lo)
            })
        {
            p.evidence.boundary = true;
            p.compound = 1;
            p.evidence.uncertain_paint = false;
            p.evidence.witness = Witness::RoundStroke;
        }
        if interior == Partial
            || (outline == Partial && !stroke.is_zero())
            || (kind == PaintKind::Opaque
                && !stroke.is_zero()
                && style("stroke-dasharray", "none") != "none")
        {
            if kind == PaintKind::Opaque && style("stroke-dasharray", "none") != "none" {
                if style("stroke-linecap", "butt") == "square" {
                    p.radius += stroke.clone();
                }
                if p.evidence.witness == Witness::RoundStroke {
                    p.evidence.witness = Witness::None;
                }
            }
            // A fade may eliminate precisely the point witnessing contact
            // or overflow. The full shape still bounds every painted pixel.
            p.evidence.outer = true;
            p.evidence.boundary = false;
            p.evidence.uncertain_paint = true;
        }
        Ok(fill || !stroke.is_zero())
    }
}
