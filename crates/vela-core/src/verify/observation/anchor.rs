//! Decode just the requested attribute. Endpoint interpolation is affine for
//! matching SVG commands, including relative ones. Reuse the anchor solver by
//! representing the endpoint as the innermost translation of the origin.
use super::*;
use crate::verify::artifact::{self, coord};
use num_traits::Signed;
use std::collections::BTreeSet;

use keyframes::{axis, samples};
fn line(n: &Node, x: &str, y: &str, fuel: &mut usize) -> Check<Track> {
    let a = axis(n, x, fuel)?;
    let b = axis(n, y, fuel)?;
    if a.clock.is_some() && b.clock.is_some() && a.clock != b.clock {
        return Err("Expected matching line coordinate periods".into());
    }
    let underlying = |v: &mut Vec<(Q, Vec<Q>)>| {
        if !a.before.is_empty() || !b.before.is_empty() {
            let base = |t: &Track| t.before.first().unwrap_or(&t.keys[0].1[0]).clone();
            v.insert(0, (int(0), vec![base(&a), base(&b)]))
        }
    };
    if !a.splines.is_empty() || !b.splines.is_empty() {
        // A single interpolation parameter can drive both axes only when
        // one is constant or their knot grids and timing functions agree.
        if a.clock.is_some()
            && b.clock.is_some()
            && (a.splines != b.splines
                || a.keys.iter().map(|k| &k.0).ne(b.keys.iter().map(|k| &k.0)))
        {
            return Err("Expected matching spline clocks on line coordinates".into());
        }
        let track = if a.splines.is_empty() { &b } else { &a };
        let mut rows = track
            .keys
            .iter()
            .enumerate()
            .map(|(i, (u, _))| {
                let axis = |t: &Track| t.keys[if t.clock.is_some() { i } else { 0 }].1[0].clone();
                (u.clone(), vec![axis(&a), axis(&b)])
            })
            .collect();
        underlying(&mut rows);
        return Ok(Track::new(
            Kind::Translate,
            rows,
            track.clock.clone(),
            track.splines.clone(),
        ));
    }
    let knots: BTreeSet<_> = a
        .keys
        .iter()
        .chain(&b.keys)
        .map(|(u, _)| u.clone())
        .collect();
    let mut rows = knots
        .into_iter()
        .map(|u| {
            let v = vec![a.linear_row(&u)[0].clone(), b.linear_row(&u)[0].clone()];
            (u, v)
        })
        .collect();
    underlying(&mut rows);
    Ok(Track::new(
        Kind::Translate,
        rows,
        a.clock.or(b.clock),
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
        let (first, p) = if key == "points" {
            path::point_endpoints(s, fuel, &mut signature)?
        } else {
            path::endpoints(s, fuel, &mut signature)?
        };
        if signature.len() < 2 || template.as_ref().is_some_and(|s| s != &signature) {
            return Err("Expected matching open path commands across keyframes".into());
        }
        template = Some(signature);
        start.push((u.clone(), first.to_vec()));
        end.push((u, p.to_vec()));
    }
    Ok([
        Track::new(Kind::Translate, start, d.clone(), splines.clone()),
        Track::new(Kind::Translate, end, d, splines),
    ])
}

impl Scene {
    fn endpoint(&self, id: &str, op: &str, fuel: &mut usize) -> Check<&Track> {
        let e = &self.elements[self.index(id)?];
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
            let u = tr.phase(t, true);
            let v = tr.row(&u, fuel)?;
            self.left_point(id, time, [v[0].clone(), v[1].clone()], fuel, trace)
        } else {
            let p = tr.apply([scalar(0), scalar(0)], time, fuel)?;
            self.point(id, time, p, fuel, trace)
        }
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
                    if track.clock.is_some() {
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

// Offset axes cannot be handed to the synchronized circle solver. Reuse
// the same clocks and bounds as every other moving shape instead.
impl Scene {
    pub(in crate::verify) fn shifted_circle(&self, id: &str) -> bool {
        self.ids.get(id).is_some_and(|&i| {
            let n = &self.elements[i].node;
            n.name == "circle"
                && n.children.iter().any(|a| {
                    matches!(get(a, "attributeName"), "cx" | "cy")
                        && !matches!(get(a, "begin"), "" | "0" | "0s" | "0ms")
                })
        })
    }

    pub(in crate::verify) fn circle_observation(
        &self,
        id: &str,
        op: &str,
        time: &Range,
        fuel: &mut usize,
    ) -> Check<Point> {
        self.scale()?;
        let n = &self.elements[*self.ids.get(id).ok_or("Missing circle")?].node;
        if n.name != "circle"
            || n.children
                .iter()
                .any(|a| a.name != "animate" || !matches!(get(a, "attributeName"), "cx" | "cy"))
        {
            return Err("Expected fixed-radius circle with animated coordinates".into());
        }
        let left = op.starts_with("@left");
        if time.lo < int(0) || left && time.lo.is_zero() {
            return Err("Invalid SVG time".into());
        }
        let speed = op.to_ascii_lowercase().contains("speed");
        let radius = op.to_ascii_lowercase().contains("radius");
        let r = coord(get(n, "r"))?;
        if r < int(0) {
            return Err("Negative circle radius".into());
        }
        let mut value = |k: &str| -> Check<Range> {
            let track = axis(n, k, fuel)?;
            let (pos, rate) = track.at(&track.phase(&time.lo, left), left, speed, fuel)?;
            let mut v = if speed { rate } else { pos }.remove(0);
            if time.lo < time.hi {
                if left {
                    return Err("Expected a single left limit".into());
                }
                if !speed {
                    track.segments(time, fuel, |a, b| {
                        include(&mut v, &a[0]);
                        include(&mut v, &b[0]);
                        Ok(())
                    })?;
                } else if let Some(c) = &track.clock {
                    if !track.splines.is_empty() {
                        return Err("Expected linear velocity segments".into());
                    }
                    // The rate is constant until the next change. Include
                    // only knots actually visited in this interval.
                    for (u, _) in &track.keys[..track.keys.len() - 1] {
                        let first = &c.begin + u * &c.period;
                        let t = &first
                            + ((&time.lo - &first) / &c.period).ceil().max(int(0)) * &c.period;
                        if t <= time.hi {
                            let (_, rate) = track.at(&Some(u.clone()), false, true, fuel)?;
                            include(&mut v, &rate[0].lo);
                            include(&mut v, &rate[0].hi);
                        }
                    }
                }
            }
            Ok(v)
        };
        let mut p = if radius {
            [Range::point(r), scalar(0)]
        } else {
            [value("cx")?, value("cy")?]
        };
        for t in self.chain(id, time, fuel)? {
            let row = &t.keys[0].1;
            if t.clock.is_some() {
                return Err("Moving circle coordinate system".into());
            }
            match t.kind {
                Kind::Translate if speed || radius => continue,
                Kind::Translate => (),
                Kind::Scale if row[0].abs() == row[1].abs() => (),
                Kind::Rotate if (&row[0] / int(90)).is_integer() => {
                    if radius {
                        continue;
                    }
                    if speed {
                        p = t.apply_piece(
                            &p,
                            &[Range::point(row[0].clone()), scalar(0), scalar(0)],
                        )?;
                        continue;
                    }
                }
                _ => return Err("Unsupported circle coordinate system".into()),
            }
            p = t.apply(p, time, fuel)?;
        }
        if radius {
            p[0] = p[0].abs();
        }
        Ok(p)
    }
}
impl Scene {
    fn chain(&self, id: &str, time: &Range, fuel: &mut usize) -> Check<Vec<&Track>> {
        if time.lo < Q::zero() {
            return Err("Expected nonnegative SVG time".into());
        }
        let mut result = vec![];
        for index in self.lineage(Some(self.index(id)?)) {
            let e = &self.elements[index];
            if e.node.name == "use" {
                return Err("Use a containing group for an instance anchor".into());
            }
            let frames = e
                .tracks
                .get_or_init(|| tracks(&e.node, e.parent.is_none()))
                .as_ref()
                .map_err(Clone::clone)?;
            *fuel = fuel
                .checked_sub(1 + frames.len() * 8)
                .ok_or("Verification budget exceeded")?;
            result.extend(frames.iter().rev());
        }
        Ok(result)
    }
    pub(in crate::verify) fn point(
        &self,
        id: &str,
        time: &Range,
        p: Point,
        fuel: &mut usize,
        trace: &mut Trace,
    ) -> Check<Point> {
        let tracks = meter(&mut trace.chain, fuel, |f| self.chain(id, time, f))?;
        meter(&mut trace.bounds, fuel, |f| transform(&tracks, p, time, f))
    }
    pub(in crate::verify) fn left_point(
        &self,
        id: &str,
        time: &Range,
        mut p: Point,
        fuel: &mut usize,
        trace: &mut Trace,
    ) -> Check<Point> {
        let t = time.singleton()?;
        if t <= &Q::zero() {
            return Err("Expected a positive time for a left limit".into());
        }
        let tracks = meter(&mut trace.chain, fuel, |f| self.chain(id, time, f))?;
        meter(&mut trace.bounds, fuel, |f| {
            for track in tracks {
                charge(f, 5)?;
                let phase = track.phase(t, true);
                let v = track.row(&phase, f)?;
                p = track.apply_piece(&p, &v)?;
            }
            Ok(p)
        })
    }
    pub(in crate::verify) fn distance(
        &self,
        a: (&str, Point, &str),
        b: (&str, Point, &str),
        time: &Range,
        fuel: &mut usize,
        trace: &mut Trace,
    ) -> Check<Range> {
        let mut left = meter(&mut trace.chain, fuel, |f| self.chain(a.0, time, f))?;
        let mut right = meter(&mut trace.chain, fuel, |f| self.chain(b.0, time, f))?;
        for (chain, (id, _, op)) in [(&mut left, &a), (&mut right, &b)] {
            if *op != "svg.point" {
                chain.insert(0, self.endpoint(id, op, fuel)?);
            }
        }
        // A shared outer isometry cancels under the norm, even when animated.
        while let (Some(x), Some(y)) = (left.last(), right.last()) {
            if !matches!(x.kind, Kind::Translate | Kind::Rotate) {
                break;
            }
            if !std::ptr::eq(*x, *y) && x != y {
                break;
            }
            left.pop();
            right.pop();
        }
        if let Some(distance) = meter(&mut trace.symbolic, fuel, |f| {
            motion::distance((&left, &a.1), (&right, &b.1), time, f, &mut trace.peak_time)
        })? {
            return Ok(distance);
        }
        meter(&mut trace.bounds, fuel, |fuel| {
            // Preserve correlation between X and Y for a moving anchor versus
            // a fixed one. Independent coordinate bounds can include the origin
            // even for a segment that never crosses it.
            for (moving, p, fixed, q) in [(&left, &a.1, &right, &b.1), (&right, &b.1, &left, &a.1)]
            {
                if let [translation] = moving.as_slice() {
                    if translation.kind == Kind::Translate
                        && fixed.iter().all(|t| t.clock.is_none())
                    {
                        let origin = transform(fixed, q.clone(), time, fuel)?;
                        if p.iter().chain(&origin).all(|r| r.lo == r.hi) {
                            let offset = |row: &[Q]| {
                                [
                                    &row[0] + &p[0].lo - &origin[0].lo,
                                    &row[1] + &p[1].lo - &origin[1].lo,
                                ]
                            };
                            let mut bounds = None;
                            translation.segments(time, fuel, |start, end| {
                                for (_, v) in artifact::segment(&offset(start), &offset(end)) {
                                    include(
                                        bounds.get_or_insert_with(|| Range::point(v.clone())),
                                        &v,
                                    );
                                }
                                Ok(())
                            })?;
                            return bounds.ok_or("Empty translation")?.bounded()?.sqrt();
                        }
                    }
                }
            }
            let [x, y] = transform(&left, a.1, time, fuel)?;
            let [u, v] = transform(&right, b.1, time, fuel)?;
            let dx = x.op("-", &u)?.op("^", &scalar(2))?;
            let dy = y.op("-", &v)?.op("^", &scalar(2))?;
            dx.op("+", &dy)?.sqrt()
        })
    }
}
fn meter<T>(
    count: &mut usize,
    fuel: &mut usize,
    work: impl FnOnce(&mut usize) -> Check<T>,
) -> Check<T> {
    let before = *fuel;
    let result = work(fuel);
    *count += before - *fuel;
    result
}
fn transform(chain: &[&Track], mut p: Point, time: &Range, fuel: &mut usize) -> Check<Point> {
    for track in chain {
        p = track.apply(p, time, fuel)?
    }
    Ok(p)
}
