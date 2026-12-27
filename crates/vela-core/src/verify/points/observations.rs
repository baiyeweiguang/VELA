//! Decode just the requested attribute. Endpoint interpolation is affine for
//! matching SVG commands, including relative ones. Reuse the anchor solver by
//! representing the endpoint as the innermost translation of the origin.
use super::*;
use crate::{
    model::path_commands::Commands,
    verify::artifact::{self, coord},
};
use num_traits::Signed;
use std::collections::BTreeSet;

type Samples<'a> = (Option<Q>, Vec<(Q, &'a str)>, Vec<Spline>);
pub(super) fn samples<'a>(n: &'a Node, key: &str, default: &'a str) -> Check<Samples<'a>> {
    let mut anim = n
        .children
        .iter()
        .filter(|a| a.name == "animate" && get(a, "attributeName") == key);
    let Some(a) = anim.next() else {
        return Ok((
            None,
            vec![(Q::zero(), n.attrs.get(key).map_or(default, String::as_str))],
            vec![],
        ));
    };
    if anim.next().is_some()
        || a.attrs.keys().any(|k| {
            !matches!(
                k.as_str(),
                "attributeName"
                    | "values"
                    | "from"
                    | "to"
                    | "dur"
                    | "keyTimes"
                    | "keySplines"
                    | "calcMode"
                    | "begin"
                    | "repeatCount"
                    | "id"
            )
        })
    {
        return Err(format!("Expected one animation of {key}"));
    }
    let d = artifact::duration(a)?;
    let rows = match (
        a.attrs.get("values"),
        a.attrs.get("from"),
        a.attrs.get("to"),
    ) {
        (Some(v), None, None) => v.split(';').take(2050).collect::<Vec<_>>(),
        (None, Some(x), Some(y)) => vec![x.as_str(), y.as_str()],
        _ => return Err("Expected values or from/to".into()),
    };
    let times = artifact::key_times(a, rows.len())?;
    let splines = spline::read(a, rows.len())?;
    Ok((Some(d), times.into_iter().zip(rows).collect(), splines))
}

pub(super) fn axis(n: &Node, key: &str, fuel: &mut usize) -> Check<Track> {
    let (d, rows, splines) = samples(n, key, "0")?;
    charge(fuel, rows.len())?;
    let rows = rows
        .into_iter()
        .map(|(u, s)| Ok((u, vec![coord(s.trim())?])))
        .collect::<Check<_>>()?;
    Ok(Track::new(Kind::Translate, rows, d, splines))
}

fn line(n: &Node, x: &str, y: &str, fuel: &mut usize) -> Check<Track> {
    let a = axis(n, x, fuel)?;
    let b = axis(n, y, fuel)?;
    if a.period.is_some() && b.period.is_some() && a.period != b.period {
        return Err("Expected matching line coordinate periods".into());
    }
    if !a.splines.is_empty() || !b.splines.is_empty() {
        // A single interpolation parameter can drive both axes only when
        // one is constant or their knot grids and timing functions agree.
        if a.period.is_some()
            && b.period.is_some()
            && (a.splines != b.splines
                || a.keys.iter().map(|k| &k.0).ne(b.keys.iter().map(|k| &k.0)))
        {
            return Err("Expected matching spline clocks on line coordinates".into());
        }
        let track = if a.splines.is_empty() { &b } else { &a };
        let rows = track
            .keys
            .iter()
            .enumerate()
            .map(|(i, (u, _))| {
                let axis = |t: &Track| t.keys[if t.period.is_some() { i } else { 0 }].1[0].clone();
                (u.clone(), vec![axis(&a), axis(&b)])
            })
            .collect();
        return Ok(Track::new(
            Kind::Translate,
            rows,
            track.period.clone(),
            track.splines.clone(),
        ));
    }
    let knots: BTreeSet<_> = a
        .keys
        .iter()
        .chain(&b.keys)
        .map(|(u, _)| u.clone())
        .collect();
    let rows = knots
        .into_iter()
        .map(|u| {
            let v = vec![a.linear_row(&u)[0].clone(), b.linear_row(&u)[0].clone()];
            (u, v)
        })
        .collect();
    Ok(Track::new(
        Kind::Translate,
        rows,
        a.period.or(b.period),
        vec![],
    ))
}

fn endpoints(n: &Node, fuel: &mut usize) -> Check<[Track; 2]> {
    let key = match n.name.as_str() {
        "line" => return Ok([line(n, "x1", "y1", fuel)?, line(n, "x2", "y2", fuel)?]),
        "polyline" => "points",
        "path" => "d",
        _ => return Err("Endpoints require a line, polyline or single open path".into()),
    };
    let (d, rows, splines) = samples(n, key, "")?;
    let (mut start, mut end) = (vec![], vec![]);
    let mut template = None;
    for (u, s) in rows {
        let mut signature = vec![];
        let mut p = [Q::zero(), Q::zero()];
        let mut first = None;
        if key == "points" {
            let points = state::shape::points(s, fuel)?;
            first = points.first().map(|v| v[0].clone());
            if let Some(q) = points.last() {
                p = q[0].clone()
            }
            signature.resize(points.len(), (b'L', false));
        } else {
            let mut reader = Commands::new(s, 0);
            loop {
                let mut coords = vec![];
                let Some(cmd) = reader
                    .next_with(|s| coords.push(coord(s)))
                    .map_err(|_| "Invalid SVG path")?
                else {
                    break;
                };
                charge(fuel, 4 + coords.len())?;
                if cmd.op == b'Z' || (cmd.op == b'M') != first.is_none() {
                    return Err("Expected one open SVG subpath".into());
                }
                signature.push((cmd.op, cmd.relative));
                let coords = coords.into_iter().collect::<Check<Vec<_>>>()?;
                let mut set = |i: usize, q: &Q| {
                    if cmd.relative {
                        p[i] += q
                    } else {
                        p[i] = q.clone()
                    }
                };
                match cmd.op {
                    b'H' => set(0, &coords[0]),
                    b'V' => set(1, &coords[0]),
                    _ => {
                        set(0, &coords[coords.len() - 2]);
                        set(1, &coords[coords.len() - 1])
                    }
                }
                first.get_or_insert_with(|| p.clone());
            }
        }
        if signature.len() < 2 || template.as_ref().is_some_and(|s| s != &signature) {
            return Err("Expected matching open path commands across keyframes".into());
        }
        template = Some(signature);
        start.push((u.clone(), first.ok_or("Missing path start")?.to_vec()));
        end.push((u, p.to_vec()));
    }
    Ok([
        Track::new(Kind::Translate, start, d.clone(), splines.clone()),
        Track::new(Kind::Translate, end, d, splines),
    ])
}

impl Scene {
    pub(super) fn endpoint(&self, id: &str, op: &str, fuel: &mut usize) -> Check<&Track> {
        let e = &self.elements[*self
            .ids
            .get(id)
            .ok_or_else(|| format!("Unknown SVG id {id}"))?];
        let pair = e
            .endpoints
            .get_or_init(|| endpoints(&e.node, fuel))
            .as_ref()
            .map_err(Clone::clone)?;
        Ok(&pair[usize::from(matches!(op, "@end" | "@leftEnd"))])
    }
    pub(in crate::verify) fn endpoint_at(
        &self,
        id: &str,
        op: &str,
        time: &Range,
        fuel: &mut usize,
        trace: &mut Trace,
    ) -> Check<Point> {
        if time.lo.is_negative() || (op.starts_with("@left") && time.lo.is_zero()) {
            return Err("Expected nonnegative SVG time and positive left limits".into());
        }
        let tr = self.endpoint(id, op, fuel)?;
        if op.starts_with("@left") {
            let t = time.singleton()?;
            let u = tr.period.as_ref().map_or_else(Q::zero, |d| {
                let u = (t % d) / d;
                if u.is_zero() {
                    Q::one()
                } else {
                    u
                }
            });
            let v = tr.row(&u, fuel)?;
            self.left_point(id, time, [v[0].clone(), v[1].clone()], fuel, trace)
        } else {
            let p = tr.apply([scalar(0), scalar(0)], time, fuel)?;
            self.point(id, time, p, fuel, trace)
        }
    }

    // Missing physical dimensions still permit a design-space viewport.
    pub(super) fn viewport_box(&self) -> Check<([Q; 4], Option<Q>)> {
        let n = &self.elements[0].node;
        self.elements[0]
            .tracks
            .get_or_init(|| tracks(n, true))
            .as_ref()
            .map_err(Clone::clone)?;
        if !matches!(
            get(n, "preserveAspectRatio"),
            "" | "xMidYMid" | "xMidYMid meet"
        ) || n
            .children
            .iter()
            .any(|a| matches!(get(a, "attributeName"), "width" | "height" | "x" | "y"))
        {
            return Err("Expected a static xMidYMid meet viewport".into());
        }
        let size = |key| -> Check<Q> {
            let raw = get(n, key);
            let v = coord(raw.strip_suffix("px").unwrap_or(raw))?;
            if v <= Q::zero() {
                return Err("Expected positive fixed dimensions".into());
            }
            Ok(v)
        };
        let fixed = match (get(n, "width"), get(n, "height")) {
            ("", "") => None,
            _ => Some((size("width")?, size("height")?)),
        };
        if !n.attrs.contains_key("viewBox") {
            let (w, h) = fixed.ok_or("Expected a viewBox or fixed viewport")?;
            return Ok(([int(0), int(0), w, h], Some(Q::one())));
        }
        let [x, y, w, h]: [Q; 4] = numbers(get(n, "viewBox"))?
            .try_into()
            .map_err(|_| "Invalid viewBox")?;
        if w <= Q::zero() || h <= Q::zero() {
            return Err("Expected a positive viewBox".into());
        }
        if let Some((a, b)) = fixed {
            let scale = (&a / &w).min(&b / &h);
            let (dx, dy) = (a / &scale, b / &scale);
            return Ok((
                [x + (w - &dx) / int(2), y + (h - &dy) / int(2), dx, dy],
                Some(scale),
            ));
        }
        Ok(([x, y, w, h], None))
    }
    pub(in crate::verify) fn scale(&self) -> Check<Q> {
        self.viewport_box()?
            .1
            .ok_or_else(|| "Expected a fixed viewport for px(...)".into())
    }
    pub(in crate::verify) fn circle(&self, id: &str) -> Check<&artifact::Circle> {
        let e = &self.elements[*self
            .ids
            .get(id)
            .ok_or_else(|| format!("Missing circle {id}"))?];
        e.circle
            .get_or_init(|| {
                if e.node.name != "circle" {
                    return Err(format!("#{id} is not a circle"));
                }
                let mut fuel = 65536;
                let chain = self.chain(id, &scalar(0), &mut fuel)?;
                let mut n = e.node.clone();
                n.attrs.shift_remove("transform");
                n.attrs.shift_remove("class");
                let mut c = artifact::read_circle(&n)?;
                for track in chain {
                    let row = &track.keys[0].1;
                    if track.period.is_some() {
                        return Err("Moving circle coordinate system".into());
                    }
                    match track.kind {
                        Kind::Translate => (),
                        Kind::Scale if row[0].abs() == row[1].abs() => c.r *= row[0].abs(),
                        Kind::Rotate if (&row[0] / int(90)).is_integer() => (),
                        _ => return Err("Unsupported circle coordinate system".into()),
                    }
                    charge(&mut fuel, c.pts.len())?;
                    for p in &mut c.pts {
                        let [x, y] =
                            track.apply(p.clone().map(Range::point), &scalar(0), &mut fuel)?;
                        *p = [x.singleton()?.clone(), y.singleton()?.clone()];
                    }
                }
                Ok(c)
            })
            .as_ref()
            .map_err(Clone::clone)
    }
}
