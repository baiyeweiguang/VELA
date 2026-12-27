//! Resolve only the selected subtree, its coordinate systems and local
//! instances. Paint is inherited along the instance path, before clipping.
use super::*;
use crate::verify::artifact::coord;
use observations::axis;
mod clips;
mod layers;

fn rectangle(x: Range, y: Range, w: Range, h: Range, r: Q) -> Check<Part> {
    let pad = Range::point(r.clone());
    let a = x.op("+", &pad)?;
    let b = y.op("+", &pad)?;
    let c = x.op("+", &w)?.op("-", &pad)?;
    let d = y.op("+", &h)?.op("-", &pad)?;
    Ok(Part {
        points: vec![
            [a.clone(), b.clone()],
            [c.clone(), b],
            [c, d.clone()],
            [a, d],
        ],
        radius: r,
        ..Part::new(vec![], true)
    })
}

pub(super) struct Query<'a> {
    time: &'a Range,
    painted: bool,
    left: bool,
    // Shared ancestors often transform hundreds of vertices in the same slice.
    transforms: std::cell::RefCell<HashMap<*const Track, Transform>>,
}
impl Query<'_> {
    fn sample(&self, t: &Track, fuel: &mut usize) -> Check<Vec<Range>> {
        let time = self.time.singleton()?;
        let u = t.phase(time, self.left);
        t.row(&u, fuel)
    }
    pub(super) fn ranges(&self, t: &Track, fuel: &mut usize) -> Check<Vec<Range>> {
        let size = t.keys[0].1.len();
        charge(fuel, size.saturating_mul(t.keys.len()))?;
        if self.left {
            return self.sample(t, fuel);
        }
        let mut result: Vec<Range> = vec![];
        t.segments(self.time, fuel, |a, b| {
            if result.is_empty() {
                result.extend(a.iter().cloned().map(Range::point));
            }
            for ((r, x), y) in result.iter_mut().zip(a).zip(b) {
                include(r, x);
                include(r, y);
            }
            Ok(())
        })?;
        Ok(result)
    }

    fn axis(&self, n: &Node, key: &str, fuel: &mut usize) -> Check<Range> {
        let t = axis(n, key, fuel)?;
        if self.left {
            return Ok(self.sample(&t, fuel)?.remove(0));
        }
        let mut result: Option<Range> = None;
        t.segments(self.time, fuel, |a, b| {
            let value = result.get_or_insert_with(|| Range::point(a[0].clone()));
            include(value, &a[0]);
            include(value, &b[0]);
            Ok(())
        })?;
        result.ok_or_else(|| "Missing SVG coordinate".into())
    }

    fn parts(&self, e: &Element, fuel: &mut usize) -> Check<Vec<Part>> {
        if self.painted
            && e.node.name == "path"
            && get(&e.node, "d").contains(['A', 'a'])
            && !e
                .node
                .children
                .iter()
                .any(|a| get(a, "attributeName") == "d")
        {
            return Ok(vec![arc::read(get(&e.node, "d"), fuel)?]);
        }
        Ok(
            if matches!(e.node.name.as_str(), "path" | "polyline" | "polygon") {
                e.contours
                    .get_or_init(|| Contours::read(&e.node, fuel))
                    .as_ref()
                    .map_err(Clone::clone)?
                    .parts(self, fuel)?
            } else {
                vec![self.shape(&e.node, fuel)?]
            },
        )
    }
    fn shape(&self, n: &Node, fuel: &mut usize) -> Check<Part> {
        let mut value = |k| self.axis(n, k, fuel);
        let positive = |v: Range| {
            if v.lo <= int(0) {
                Err("Expected positive shape dimensions")
            } else {
                Ok(v)
            }
        };
        match n.name.as_str() {
            "circle" | "ellipse" => {
                let p = [value("cx")?, value("cy")?];
                let (a, b) = if n.name == "circle" {
                    let r = positive(value("r")?)?;
                    (r.clone(), r)
                } else {
                    (positive(value("rx")?)?, positive(value("ry")?)?)
                };
                if a.lo == a.hi && b.lo == b.hi && a.lo == b.lo {
                    let mut part = Part::point(p);
                    part.radius = a.lo;
                    Ok(part)
                } else {
                    let [x, y] = p;
                    let mut part = rectangle(
                        x.op("-", &a)?,
                        y.op("-", &b)?,
                        a.op("*", &scalar(2))?,
                        b.op("*", &scalar(2))?,
                        int(0),
                    )?;
                    part.outer = true;
                    part.boundary = false;
                    Ok(part)
                }
            }
            "rect" => {
                let (x, y, w, h) = (
                    value("x")?,
                    value("y")?,
                    positive(value("width")?)?,
                    positive(value("height")?)?,
                );
                let rx = n
                    .attrs
                    .get("rx")
                    .or_else(|| n.attrs.get("ry"))
                    .map(|v| coord(v))
                    .transpose()?
                    .unwrap_or_default();
                let ry = n
                    .attrs
                    .get("ry")
                    .map(|v| coord(v))
                    .transpose()?
                    .unwrap_or_else(|| rx.clone());
                if rx < int(0) || ry < int(0) {
                    return Err("Negative corner radius".into());
                }
                let rounded = rx != ry || &rx * int(2) > w.lo || &ry * int(2) > h.lo;
                let mut part = rectangle(x, y, w, h, if rounded { int(0) } else { rx })?;
                part.outer = rounded;
                part.boundary = !rounded;
                Ok(part)
            }
            "line" => Ok(Part::new(
                vec![[value("x1")?, value("y1")?], [value("x2")?, value("y2")?]],
                false,
            )),
            _ => Err(format!("Unsupported region geometry on {}", n.name)),
        }
    }
}

// No enclosed area exists if the entire control polygon is collinear.
fn unfilled(p: &Part, n: &Node) -> bool {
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
fn uncertain_area(p: &Part, n: &Node, fuel: &mut usize) -> Check<bool> {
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
enum PaintKind {
    Painted,
    Visible,
    Opaque,
}

impl Scene {
    fn paint(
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
        let style = |k: &str, default: &str| {
            path.iter()
                .rev()
                .find_map(|e| e.node.attrs.get(k))
                .map_or_else(|| default.to_owned(), Clone::clone)
        };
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
            let alpha = &state::paint::color(&value)?[3];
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
        p.filled_path = interior == Full
            && p.compound == 1
            && matches!(n.name.as_str(), "polygon" | "polyline" | "path");
        p.filled_ellipse = interior == Full
            && p.outer
            && matches!(n.name.as_str(), "ellipse" | "circle")
            && p.points.len() == 4;
        let closed = p.closed;
        let exact_rect = n.name == "rect" && !p.outer && !p.moving();
        if fill {
            p.closed = true
        } else if n.name != "line" {
            p.outer = true;
            p.boundary = false;
        }
        if matches!(n.name.as_str(), "polygon" | "polyline" | "path") && p.outer {
            p.boundary = false;
            p.uncertain_paint = true;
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
                        p.stroke_inset = Some(Box::new(std::array::from_fn(|i| {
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
                        p.outer = true;
                        p.boundary = false;
                        p.uncertain_paint = outline == Partial;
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
                    p.outer = true;
                    // A nonzero round stroke contains a pen disk at each
                    // point of its centreline. Other joins give outer bounds.
                    let nonzero = p.points[1..].iter().any(|pt| {
                        pt.iter()
                            .zip(&p.points[0])
                            .any(|(x, y)| x.hi < y.lo || y.hi < x.lo)
                    });
                    p.boundary =
                        nonzero && join == "round" && (closed || cap == "round") && p.compound == 1;
                    p.uncertain_paint = !nonzero;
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
            p.boundary = true;
            p.compound = 1;
            p.uncertain_paint = false;
            p.stroke_only = true;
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
                p.stroke_only = false;
            }
            // A fade may eliminate precisely the point witnessing contact
            // or overflow. The full shape still bounds every painted pixel.
            p.outer = true;
            p.boundary = false;
            p.uncertain_paint = true;
        }
        Ok(fill || !stroke.is_zero())
    }
}
impl Query<'_> {
    fn map(&self, p: &mut Part, path: &[&Element], fuel: &mut usize) -> Check<bool> {
        if p.arc.as_ref().is_some_and(|arc| p.radius == arc.radius) {
            return Err("Expected a stroked circular arc".into());
        }
        for e in path.iter().rev() {
            let n = &e.node;
            let tracks = e
                .tracks
                .get_or_init(|| {
                    if n.name == "defs"
                        && n.children.is_empty()
                        && ![
                            "style",
                            "class",
                            "transform",
                            "transform-origin",
                            "transform-box",
                        ]
                        .iter()
                        .any(|k| n.attrs.contains_key(*k))
                    {
                        // A named definition has its own coordinates. An instance
                        // traverses the reference, never the definition's ancestors.
                        Ok(Vec::new())
                    } else if n.name == "clipPath" {
                        if !matches!(get(n, "clipPathUnits"), "" | "userSpaceOnUse") {
                            return Err("Expected a userSpaceOnUse clip path".into());
                        }
                        read_tracks(n, false, true)
                    } else if n.name == "use" {
                        if n.children.iter().any(|a| a.name != "animateTransform") {
                            return Err("Unsupported animated instance".into());
                        }
                        read_tracks(n, false, true)
                    } else {
                        tracks(n, e.parent.is_none())
                    }
                })
                .as_ref()
                .map_err(Clone::clone)?;
            if n.name == "use" {
                let dx = self.axis(n, "x", fuel)?;
                let dy = self.axis(n, "y", fuel)?;
                for [x, y] in &mut p.points {
                    *x = x.op("+", &dx)?;
                    *y = y.op("+", &dy)?
                }
            }
            for tr in tracks.iter().rev() {
                charge(fuel, 1 + p.points.len())?;
                let key = std::ptr::from_ref(tr);
                let mut cache = self.transforms.borrow_mut();
                if let std::collections::hash_map::Entry::Vacant(entry) = cache.entry(key) {
                    let args = self.ranges(tr, fuel)?;
                    let trig = if tr.kind == Kind::Rotate {
                        Some(rotation(&args[0])?)
                    } else {
                        None
                    };
                    entry.insert(Transform { args, trig });
                }
                let transform = &cache[&key];
                if self.painted && transform.singular(tr.kind)? {
                    // A non-invertible SVG transform disables painting, even
                    // though a geometric anchor can still have coordinates.
                    return Ok(false);
                }
                transform.apply(tr, p)?;
            }
        }
        Ok(true)
    }
}

struct Transform {
    args: Vec<Range>,
    trig: Option<(Range, Range)>,
}
impl Transform {
    fn singular(&self, kind: Kind) -> Check<bool> {
        let v = &self.args;
        match kind {
            Kind::Scale => {
                for r in v {
                    if r.lo <= int(0) && r.hi >= int(0) {
                        if r.lo == r.hi {
                            return Ok(true);
                        }
                        return Err("Bounds overlap".into());
                    }
                }
                Ok(false)
            }
            Kind::Matrix => Ok(&v[0].lo * &v[3].lo == &v[1].lo * &v[2].lo),
            _ => Ok(false),
        }
    }
    fn apply(&self, tr: &Track, part: &mut Part) -> Check<()> {
        if part.arc.is_some() && tr.kind != Kind::Translate {
            return Err("Expected translation of a circular stroke".into());
        }
        let v = &self.args;
        // A non-similarity maps a disk to an ellipse. Propagate the row
        // norms as coordinate padding, preserving an outer enclosure.
        let mut pad = None;
        if !part.radius.is_zero() {
            let unit = scalar(1);
            let norms = match tr.kind {
                Kind::Translate | Kind::Rotate => None,
                Kind::Scale
                    if v[0].lo == v[0].hi
                        && v[1].lo == v[1].hi
                        && v[0].lo.abs() == v[1].lo.abs() =>
                {
                    part.radius *= v[0].lo.abs();
                    None
                }
                Kind::Scale => Some([v[0].abs().hi, v[1].abs().hi]),
                Kind::Matrix => {
                    let row = |i: usize| {
                        v[i].op("^", &scalar(2))?
                            .op("+", &v[i + 2].op("^", &scalar(2))?)?
                            .sqrt()
                    };
                    Some([row(0)?.hi, row(1)?.hi])
                }
                Kind::SkewX | Kind::SkewY => {
                    let length = tangent(&v[0])?
                        .op("^", &scalar(2))?
                        .op("+", &unit)?
                        .sqrt()?
                        .hi;
                    Some(if tr.kind == Kind::SkewX {
                        [length, int(1)]
                    } else {
                        [int(1), length]
                    })
                }
            };
            if let Some(norms) = norms {
                pad = Some(norms.map(|k| k * &part.radius));
                part.radius = int(0);
                part.outer = true;
                part.boundary = false;
            }
        }
        for pt in &mut part.points {
            *pt = if let Some((s, c)) = &self.trig {
                let x = pt[0].op("-", &v[1])?;
                let y = pt[1].op("-", &v[2])?;
                [
                    c.op("*", &x)?.op("-", &s.op("*", &y)?)?.op("+", &v[1])?,
                    s.op("*", &x)?.op("+", &c.op("*", &y)?)?.op("+", &v[2])?,
                ]
            } else {
                tr.apply_piece(pt, v)?
            };
            if let Some(pad) = &pad {
                for (axis, r) in pt.iter_mut().zip(pad) {
                    axis.lo -= r;
                    axis.hi += r;
                }
            }
        }
        Ok(())
    }
}

impl Scene {
    pub(in crate::verify) fn viewport(&self) -> Check<Region> {
        let [x, y, w, h] = self.viewport_box()?.0.map(Range::point);
        Ok(Region(Rc::new(Expr::Parts(vec![rectangle(
            x,
            y,
            w,
            h,
            int(0),
        )?]))))
    }
    // Common outer translations and rotations cancel in distances and
    // contact tests. Compare complete tracks, never sampled matrices. Keep
    // the full ancestor path for paint and for all absolute observations.
    pub(in crate::verify) fn shared_frame(&self, ids: [&str; 2], fuel: &mut usize) -> Check<usize> {
        let ancestry = |id: &str| -> Check<Vec<usize>> {
            let mut x = self.ids.get(id).copied();
            let mut v = vec![];
            while let Some(i) = x {
                if v.len() > 128 {
                    return Err("Region expansion limit exceeded".into());
                }
                v.push(i);
                x = self.elements[i].parent;
            }
            v.reverse();
            Ok(v)
        };
        let mut depth = 0;
        for (i, j) in ancestry(ids[0])?.into_iter().zip(ancestry(ids[1])?) {
            let a = &self.elements[i];
            let b = &self.elements[j];
            if a.node.name == "use" || b.node.name == "use" {
                break;
            }
            let [x, y] = [a, b].map(|e| {
                e.tracks
                    .get_or_init(|| tracks(&e.node, e.parent.is_none()))
                    .as_ref()
            });
            let (Ok(x), Ok(y)) = (x, y) else {
                break;
            };
            charge(fuel, 1 + x.len() + y.len())?;
            if !x
                .iter()
                .all(|t| matches!(t.kind, Kind::Rotate | Kind::Translate))
                || i != j && x != y
            {
                break;
            }
            depth += 1;
        }
        Ok(depth)
    }

    pub(in crate::verify) fn region(
        &self,
        id: &str,
        op: &str,
        time: &Range,
        skip: usize,
        fuel: &mut usize,
        trace: &mut Trace,
    ) -> Check<Region> {
        let query = Query {
            time,
            transforms: Default::default(),
            left: op.starts_with("@left"),
            painted: op.to_ascii_lowercase().contains("painted"),
        };
        if time.lo < int(0) || query.left && time.lo.is_zero() {
            return Err("Invalid SVG region time".into());
        }
        let index = *self
            .ids
            .get(id)
            .ok_or_else(|| format!("Unknown SVG id {id}"))?;
        let mut path = vec![];
        let mut parent = self.elements[index].parent;
        while let Some(i) = parent {
            let e = &self.elements[i];
            path.push(e);
            parent = e.parent;
        }
        path.reverse();
        let mut parts = vec![];
        let mut stack = vec![(index, path.len())];
        let mut visits = 0;
        while let Some((i, depth)) = stack.pop() {
            visits += 1;
            charge(fuel, 1 + depth)?;
            if depth > 128 || parts.len() >= 8192 || visits > 65536 || stack.len() > 262144 {
                return Err("Region expansion limit exceeded".into());
            }
            path.truncate(depth);
            let e = &self.elements[i];
            path.push(e);
            match e.node.name.as_str() {
                "g" => stack.extend(
                    e.children
                        .iter()
                        .copied()
                        .filter(|&j| {
                            !matches!(
                                self.elements[j].node.name.as_str(),
                                "title"
                                    | "desc"
                                    | "defs"
                                    | "metadata"
                                    | "clipPath"
                                    | "mask"
                                    | "linearGradient"
                                    | "radialGradient"
                                    | "pattern"
                                    | "symbol"
                            )
                        })
                        .map(|child| (child, depth + 1)),
                ),
                "use" => {
                    let reference = e
                        .node
                        .attrs
                        .get("href")
                        .or_else(|| e.node.attrs.get("xlink:href"))
                        .and_then(|s| s.strip_prefix('#'))
                        .and_then(|key| self.ids.get(key))
                        .ok_or("Unknown local reference")?;
                    stack.push((*reference, depth + 1))
                }
                _ => {
                    let local = query.parts(e, fuel)?;
                    if parts.len() + local.len() > 8192 {
                        return Err("Region expansion limit exceeded".into());
                    }
                    let compound = local.len() > 1;
                    for mut p in local {
                        if query.painted {
                            if compound {
                                p.outer = true;
                            }
                            if !self.paint(
                                &mut p,
                                &e.node,
                                &path,
                                PaintKind::Painted,
                                fuel,
                                trace,
                            )? {
                                continue;
                            }
                        }
                        if query.map(&mut p, &path[skip..], fuel)? {
                            parts.push(p);
                        }
                    }
                }
            }
        }
        Ok(Region(Rc::new(Expr::Parts(parts))))
    }
}
