//! Resolve only the selected subtree, its coordinate systems and local
//! instances. Paint is inherited along the instance path, before clipping.
use super::*;
use crate::verify::artifact::coord;
use keyframes::axis;
mod clips;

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

pub(in crate::verify) struct Query<'a> {
    pub(in crate::verify) time: &'a Range,
    pub(in crate::verify) painted: bool,
    pub(in crate::verify) left: bool,
    // Shared ancestors often transform hundreds of vertices in the same slice.
    pub(in crate::verify) transforms: std::cell::RefCell<HashMap<*const Track, Transform>>,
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

    pub(in crate::verify) fn axis(&self, n: &Node, key: &str, fuel: &mut usize) -> Check<Range> {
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

    pub(in crate::verify) fn parts(&self, e: &Element, fuel: &mut usize) -> Check<Vec<Part>> {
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
                    part.evidence.outer = true;
                    part.evidence.boundary = false;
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
                part.evidence.outer = rounded;
                part.evidence.boundary = !rounded;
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

impl Query<'_> {
    pub(in crate::verify) fn map(
        &self,
        p: &mut Part,
        path: &[&Element],
        fuel: &mut usize,
    ) -> Check<bool> {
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
                    entry.insert(Transform::new(tr.kind, args)?);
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

impl Transform {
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
                part.evidence.outer = true;
                part.evidence.boundary = false;
            }
        }
        for pt in &mut part.points {
            *pt = self.map(tr.kind, pt)?;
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
            let mut v = vec![];
            for i in self.lineage(self.ids.get(id).copied()) {
                if v.len() > 128 {
                    return Err("Region expansion limit exceeded".into());
                }
                v.push(i);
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
        let index = self.index(id)?;
        let mut path: Vec<_> = self
            .ancestors(&self.elements[index])
            .map(|i| &self.elements[i])
            .collect();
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
                "use" => stack.push((self.instance(&e.node)?, depth + 1)),
                _ => {
                    let local = query.parts(e, fuel)?;
                    if parts.len() + local.len() > 8192 {
                        return Err("Region expansion limit exceeded".into());
                    }
                    let compound = local.len() > 1;
                    for mut p in local {
                        if query.painted {
                            if compound {
                                p.evidence.outer = true;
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
