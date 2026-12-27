//! Corresponding Bézier segments are compared by bounding their difference
//! curve. Its control polygon proves an upper bound, never a counterexample.
use super::*;
use crate::model::path_commands::Commands;
type XY = [Q; 2];
#[derive(Clone)]
pub(super) struct Motion {
    pub position: Point,
    pub rate: Point,
}
impl Motion {
    fn read(f: &Frame, i: usize, x: &str, y: &str) -> Check<Self> {
        let pair = |d| -> Check<Point> { Ok([f.num(x, i, d)?, f.num(y, i, d)?]) };
        Ok(Self {
            position: pair(false)?,
            rate: pair(true)?,
        })
    }
}
type Segment = Vec<XY>;
type Curve = Vec<Motion>;
type Parse = fn(&str, &mut usize) -> Check<Vec<Segment>>;

pub(in crate::verify::points) fn path(s: &str, fuel: &mut usize) -> Check<Vec<Segment>> {
    path_with_signature(s, fuel, &mut Vec::new())
}

pub(in crate::verify::points) fn path_with_signature(
    s: &str,
    fuel: &mut usize,
    signature: &mut Vec<(u8, bool)>,
) -> Check<Vec<Segment>> {
    parse_path(s, fuel, signature, false)
}

// For excluding a layer from a point probe only. These points enclose
// the path and must never be interpreted as its actual boundary.
pub(in crate::verify::points) fn path_enclosure(s: &str, fuel: &mut usize) -> Check<Vec<Point>> {
    Ok(parse_path(s, fuel, &mut vec![], true)?
        .into_iter()
        .flatten()
        .map(|p| p.map(Range::point))
        .collect())
}

fn parse_path(
    s: &str,
    fuel: &mut usize,
    signature: &mut Vec<(u8, bool)>,
    enclose: bool,
) -> Check<Vec<Segment>> {
    let mut reader = Commands::new(s, 0);
    let mut out = vec![];
    let mut p = [Q::zero(), Q::zero()];
    let mut start = p.clone();
    let mut previous: Option<(u8, XY)> = None;
    loop {
        let mut coords = vec![];
        let Some(cmd) = reader
            .next_with(|s| coords.push(decimal(s)))
            .map_err(|_| "Invalid path data")?
        else {
            break;
        };
        signature.push((cmd.op, cmd.relative));
        charge(fuel, 4 + coords.len())?;
        let v = coords.into_iter().collect::<Check<Vec<_>>>()?;
        let coord = |i: usize, axis: usize| {
            if cmd.relative {
                &v[i] + &p[axis]
            } else {
                v[i].clone()
            }
        };
        let pt = |i| [coord(i, 0), coord(i + 1, 1)];
        let smooth = |op| match &previous {
            Some((kind, q)) if *kind == op => std::array::from_fn(|j| int(2) * &p[j] - &q[j]),
            _ => p.clone(),
        };
        let segment = match cmd.op {
            b'M' => {
                start = pt(0);
                vec![start.clone()]
            }
            b'Z' => vec![p.clone(), start.clone()],
            b'L' => vec![p.clone(), pt(0)],
            b'H' => vec![p.clone(), [coord(0, 0), p[1].clone()]],
            b'V' => vec![p.clone(), [p[0].clone(), coord(0, 1)]],
            b'C' => vec![p.clone(), pt(0), pt(2), pt(4)],
            b'S' => vec![p.clone(), smooth(b'C'), pt(0), pt(2)],
            b'Q' => vec![p.clone(), pt(0), pt(2)],
            b'T' => vec![p.clone(), smooth(b'Q'), pt(0)],
            b'A' if enclose && v[0] == v[1] && v[0] >= int(0) => {
                // A circular arc stays within one diameter of its start.
                // SVG enlarges an undersized diameter to the chord length.
                let end = pt(5);
                let d = (&v[0] * int(2)).max((&end[0] - &p[0]).abs() + (&end[1] - &p[1]).abs());
                vec![
                    [&p[0] - &d, &p[1] - &d],
                    [&p[0] - &d, &p[1] + &d],
                    [&p[0] + &d, &p[1] - &d],
                    [&p[0] + &d, &p[1] + &d],
                    end,
                ]
            }
            _ => return Err("Cannot bound changing elliptical arc paths".into()),
        };
        previous = match segment.len() {
            3 => Some((b'Q', segment[1].clone())),
            4 => Some((b'C', segment[2].clone())),
            _ => None,
        };
        p = segment.last().unwrap().clone();
        out.push(segment);
    }
    Ok(out)
}
pub(in crate::verify::points) fn points(s: &str, fuel: &mut usize) -> Check<Vec<Segment>> {
    let mut coords = vec![];
    for token in s
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|v| !v.is_empty())
    {
        charge(fuel, 1)?;
        coords.push(decimal(token)?)
    }
    if coords.len() % 2 != 0 {
        return Err("Invalid SVG points".into());
    }
    Ok(coords
        .as_chunks::<2>()
        .0
        .iter()
        .map(|v| vec![[v[0].clone(), v[1].clone()]])
        .collect())
}
fn matching<T>(a: &[Vec<T>], b: &[Vec<T>]) -> Check<()> {
    if a.len() != b.len() || a.iter().zip(b).any(|(x, y)| x.len() != y.len()) {
        return Err("Path segment correspondence is unknown".into());
    }
    Ok(())
}

impl Motion {
    fn radii(f: &Frame, i: usize) -> Check<Self> {
        // An omitted radius follows the other axis, including its rate.
        Self::read(
            f,
            i,
            if f.active("rx", i) { "rx" } else { "ry" },
            if f.active("ry", i) { "ry" } else { "rx" },
        )
    }
    fn offset(&mut self, axis: usize, op: &str, v: &Self) -> Check<()> {
        self.position[axis] = self.position[axis].op(op, &v.position[axis])?;
        self.rate[axis] = self.rate[axis].op(op, &v.rate[axis])?;
        Ok(())
    }

    fn clamp_radii(&mut self, size: &Motion, left: bool) -> Check<()> {
        for j in 0..2 {
            let r = &self.position[j];
            let max = size.position[j].op("/", &scalar(2))?;
            if r.lo < int(0) || max.lo <= int(0) {
                return Err("Expected nonnegative radii and positive rectangle dimensions".into());
            }
            let dmax = size.rate[j].op("/", &scalar(2))?;
            if r.lo > max.hi {
                self.rate[j] = dmax;
            } else if r.hi >= max.lo {
                let dr = &self.rate[j];
                // At a tie min(r,w/2) takes the greater left slope and
                // smaller right slope. If unsure, enclose both possibilities.
                self.rate[j] = if r.lo == r.hi && max.lo == max.hi {
                    let select = |a: Q, b: Q| if left { a.max(b) } else { a.min(b) };
                    Range {
                        lo: select(dr.lo.clone(), dmax.lo),
                        hi: select(dr.hi.clone(), dmax.hi),
                    }
                } else {
                    Range {
                        lo: dr.lo.clone().min(dmax.lo),
                        hi: dr.hi.clone().max(dmax.hi),
                    }
                };
            }
            self.position[j] = Range {
                lo: r.lo.clone().min(max.lo),
                hi: r.hi.clone().min(max.hi),
            };
        }
        if self.position.iter().any(|r| r.lo.is_zero()) {
            if self.position.iter().zip(&self.rate).any(|(r, d)| {
                r.lo.is_zero() && (!r.hi.is_zero() || !d.lo.is_zero() || !d.hi.is_zero())
            }) {
                return Err("Unresolved transition to a square corner".into());
            }
            self.position = [scalar(0), scalar(0)];
            self.rate = [scalar(0), scalar(0)];
        }
        Ok(())
    }
}

fn rectangle(f: &Frame, i: usize, left: bool) -> Check<Vec<Curve>> {
    let origin = Motion::read(f, i, "x", "y")?;
    let size = Motion::read(f, i, "width", "height")?;
    let rounded = f.has("rx") || f.has("ry");
    let mut radii = Motion::radii(f, i)?;
    if rounded {
        radii.clamp_radii(&size, left)?;
    }
    let mut curves = vec![];
    for (right, bottom) in [(false, false), (true, false), (true, true), (false, true)] {
        let mut corner = origin.clone();
        if right {
            corner.offset(0, "+", &size)?;
        }
        if bottom {
            corner.offset(1, "+", &size)?;
        }
        if rounded {
            // Exact quarter ellipse with rational quadratic weights 1,1,2.
            // The adjacent straight edges are bounded by these same endpoints.
            let mut a = corner.clone();
            let mut b = corner.clone();
            a.offset(1, if bottom { "-" } else { "+" }, &radii)?;
            b.offset(0, if right { "-" } else { "+" }, &radii)?;
            curves.push(vec![a, corner, b]);
        } else {
            curves.push(vec![corner]);
        }
    }
    Ok(curves)
}

fn segments(f: &Frame, i: usize, left: bool, fuel: &mut usize) -> Check<Vec<Curve>> {
    let (key, parse): (&str, Parse) = match f.node.name.as_str() {
        "line" => {
            return Ok(vec![vec![
                Motion::read(f, i, "x1", "y1")?,
                Motion::read(f, i, "x2", "y2")?,
            ]])
        }
        "rect" => return rectangle(f, i, left),
        "path" => ("d", path),
        _ => ("points", points),
    };
    let Sample {
        from: a,
        to: b,
        progress: u,
        rate: du,
        ..
    } = f.value(key, i, "");
    let start = parse(a, fuel)?;
    if a == b {
        return Ok(start
            .into_iter()
            .map(|row| {
                row.into_iter()
                    .map(|p| Motion {
                        position: p.map(Range::point),
                        rate: [scalar(0), scalar(0)],
                    })
                    .collect()
            })
            .collect());
    }
    let end = parse(b, fuel)?;
    matching(&start, &end)?;
    start
        .iter()
        .zip(&end)
        .map(|(x, y)| {
            x.iter()
                .zip(y)
                .map(|(p, q)| {
                    let axis = |j: usize| interpolate(&p[j], &(&q[j] - &p[j]), &u);
                    let rate = |j: usize| interpolate(&Q::zero(), &(&q[j] - &p[j]), &du);
                    Ok(Motion {
                        position: [axis(0)?, axis(1)?],
                        rate: [rate(0)?, rate(1)?],
                    })
                })
                .collect()
        })
        .collect()
}

fn squared(p: &Point) -> Check<Range> {
    p[0].op("^", &scalar(2))?
        .op("+", &p[1].op("^", &scalar(2))?)
}
fn blend(a: &Point, b: &Point, t: &Q) -> Check<Point> {
    let x = Range::point(int(1) - t);
    let y = Range::point(t.clone());
    let axis = |i: usize| a[i].op("*", &x)?.op("+", &b[i].op("*", &y)?);
    Ok([axis(0)?, axis(1)?])
}

// Positive weights preserve the convex hull certificate. Subdivide the
// weights alongside the points and replay the same rule for a witness.
fn fraction(a: &Q, b: &Q, t: &Q) -> (Q, Q) {
    let w = a + (b - a) * t;
    (b * t / &w, w)
}
fn replay(points: &[Motion], weights: &[Q], t: &Q) -> Check<Motion> {
    let mut row = points.to_vec();
    let mut w = weights.to_vec();
    for n in (1..row.len()).rev() {
        for j in 0..n {
            let (v, next) = fraction(&w[j], &w[j + 1], t);
            row[j] = Motion {
                position: blend(&row[j].position, &row[j + 1].position, &v)?,
                rate: blend(&row[j].rate, &row[j + 1].rate, &v)?,
            };
            w[j] = next;
        }
    }
    Ok(row.remove(0))
}
impl Comparison<'_> {
    // Only replay a point if it blocked the proof. The proof cancels common
    // transforms. For authors the two values must use the full root frame.
    fn explain_point(&mut self, chain: &Chain, points: &[Motion; 2], segment: Option<usize>) {
        let Some(measurement) = self.failure.as_mut().or(self.measurement.as_mut()) else {
            return;
        };
        let mut pair = vec![];
        let mut vectors = vec![];
        for (i, p) in points.iter().enumerate() {
            let Ok(pos) = chain.map_point(p, i, 0) else {
                return;
            };
            let scaled = pos.map(|r| Range {
                lo: r.lo * &self.scale,
                hi: r.hi * &self.scale,
            });
            let [x, y] = scaled.each_ref().map(crate::verify::diagnostic::compact);
            vectors.push(format!("[{x}, {y}]"));
            pair.push(scaled.each_ref().map(crate::verify::diagnostic::enclosure));
        }
        let local = points
            .each_ref()
            .map(|p| p.position.each_ref().map(Range::describe));
        let at = |i: usize| format!("[{}, {}]", local[i][0], local[i][1]);
        let which = if local[0] == local[1] {
            at(0)
        } else {
            format!("{} → {}", at(0), at(1))
        };
        let attribute = if self.velocity {
            "velocity"
        } else {
            "position"
        };
        measurement["display"] = json!(format!(
            "{attribute} {} vs {} {} · local {which} · Δ {} (limit {})",
            vectors[0],
            vectors[1],
            self.unit,
            measurement["error"]["display"].as_str().unwrap(),
            show(&self.limit)
        ));
        measurement["values"] = json!(pair);
        measurement["local_points"] = json!(local);
        measurement["times"] = json!(self.times.each_ref().map(|t| format!(
            "{}{}",
            show(&t.0),
            if t.1 { "⁻" } else { "" }
        )));
        if let Some(i) = segment {
            measurement["segment"] = json!(i + 1);
        }
        if let Some(u) = &self.parameter {
            measurement["parameter"] = json!(show(u));
        }
    }
    fn test_point(&mut self, v: &Point) -> Check<bool> {
        let d = squared(v)?;
        let q = (&self.limit / &self.scale).pow(2);
        if d.hi <= q {
            return Ok(true);
        }
        let attribute = if self.velocity {
            "velocity"
        } else {
            "geometry"
        };
        let error = d.sqrt()?.op("*", &Range::point(self.scale.clone()))?;
        let bounds = crate::verify::diagnostic::enclosure(&error);
        if d.lo > q {
            self.fail(attribute, &error.lo, &self.limit.clone(), self.unit);
            if let Some(f) = &mut self.failure {
                f["error"] = bounds;
            }
            return Ok(false);
        }
        self.measurement = Some(
            json!({"attribute":attribute,"unit":self.unit,"limit":show(&self.limit),"error":bounds}),
        );
        Err("Geometry bounds overlap tolerance".into())
    }
    fn curve(
        &mut self,
        v: &[Point],
        weights: &[Q],
        depth: usize,
        start: u32,
        end: u32,
    ) -> Check<()> {
        charge(self.fuel, 4 * v.len())?;
        for (point, u) in [(&v[0], start), (v.last().unwrap(), end)] {
            let result = self.test_point(point);
            if !matches!(result, Ok(true)) {
                self.parameter = Some(int(u) / int(1 << 16));
                return result.map(|_| ());
            }
        }
        if v.len() <= 2 {
            return Ok(());
        }
        let limit = (&self.limit / &self.scale).pow(2);
        if v[1..v.len() - 1]
            .iter()
            .all(|p| squared(p).is_ok_and(|d| d.hi <= limit))
        {
            return Ok(());
        }
        if depth >= 16 {
            return Err("Inconclusive Bézier displacement bound".into());
        }
        let mut row = v.to_vec();
        let mut w = weights.to_vec();
        let (mut l, mut r, mut lw, mut rw) = (vec![], vec![], vec![], vec![]);
        for n in (0..row.len()).rev() {
            l.push(row[0].clone());
            r.push(row[n].clone());
            lw.push(w[0].clone());
            rw.push(w[n].clone());
            for j in 0..n {
                let (t, next) = fraction(&w[j], &w[j + 1], &(int(1) / int(2)));
                row[j] = blend(&row[j], &row[j + 1], &t)?;
                w[j] = next;
            }
        }
        r.reverse();
        rw.reverse();
        let mid = (start + end) / 2;
        self.curve(&l, &lw, depth + 1, start, mid)?;
        if self.failure.is_none() {
            self.curve(&r, &rw, depth + 1, mid, end)?
        }
        Ok(())
    }
    fn ellipse(&mut self, f: &Frame, chain: &Chain) -> Check<()> {
        let mut center = vec![];
        let mut radii = vec![];
        for i in 0..2 {
            center.push(Motion::read(f, i, "cx", "cy")?);
            let r = if f.node.name == "circle" {
                Motion::read(f, i, "r", "r")?
            } else {
                Motion::radii(f, i)?
            };
            radii.push(r);
        }
        let d = chain.delta(&center[0], &center[1], self.fuel)?;
        let mut cols = vec![];
        for j in 0..2 {
            for sign in [1, -1] {
                let mut p = center.clone();
                for i in 0..2 {
                    p[i].offset(j, if sign == 1 { "+" } else { "-" }, &radii[i])?;
                }
                let v = chain.delta(&p[0], &p[1], self.fuel)?;
                let result = self.test_point(&v);
                if !matches!(result, Ok(true)) {
                    self.explain_point(chain, &[p[0].clone(), p[1].clone()], None);
                    return result.map(|_| ());
                }
                if sign == 1 {
                    cols.push([v[0].op("-", &d[0])?, v[1].op("-", &d[1])?]);
                }
            }
        }
        // The difference is d + M(cos θ, sin θ). Bound the spectral norm
        // using the largest absolute row sum of MᵀM.
        let (x, y) = (&cols[0], &cols[1]);
        let cross = x[0]
            .op("*", &y[0])?
            .op("+", &x[1].op("*", &y[1])?)?
            .abs()
            .hi;
        let norm = squared(x)?.hi.max(squared(y)?.hi) + cross;
        let c = squared(&d)?.hi;
        let limit = (&self.limit / &self.scale).pow(2);
        let margin = limit - &c - &norm;
        if margin >= Q::zero() && margin.pow(2) >= int(4) * c * norm {
            Ok(())
        } else {
            Err("Inconclusive ellipse displacement bound".into())
        }
    }
    // One certificate for the entire control net. Isometries preserve the
    // current error. Rotations with a small angle difference move any point
    // by at most its radius times that angle. If the bound is too coarse,
    // fall through to the full pointwise comparison and witness search.
    fn near_pose(&mut self, chain: &Chain, a: &[Curve], b: &[Curve]) -> Check<bool> {
        if self.velocity
            || self.limit.is_zero()
            || chain
                .steps
                .iter()
                .any(|s| !matches!(s.track.kind, Kind::Rotate | Kind::Translate))
        {
            return Ok(false);
        }
        let length = |p: &[Range]| p[0].abs().hi + p[1].abs().hi;
        let delta = |x: &[Range], y: &[Range]| -> Check<Q> {
            Ok(x[0].op("-", &y[0])?.abs().hi + x[1].op("-", &y[1])?.abs().hi)
        };
        let mut error = Q::zero();
        let mut radius = Q::zero();
        for (x, y) in a.iter().flatten().zip(b.iter().flatten()) {
            charge(self.fuel, 2)?;
            error = error.max(delta(&x.position, &y.position)?);
            radius = radius.max(length(&y.position));
        }
        for step in chain.steps.iter().rev() {
            let [x, y] = &step.rows;
            if step.track.kind == Kind::Translate {
                radius += length(y);
                error += delta(x, y)?;
            } else {
                let pivot = length(&y[1..]);
                let gap = x[0].op("-", &y[0])?;
                // Use a single turn offset even if the enclosure crosses a wrap.
                let shift = ((&gap.lo + &gap.hi) / int(720)).round() * int(360);
                let radians =
                    gap.op("-", &Range::point(shift))?.abs().hi * trajectory::pi().hi / int(180);
                error += radians * (&radius + &pivot) + int(2) * delta(&x[1..], &y[1..])?;
                radius += int(2) * pivot;
            }
            Range {
                lo: Q::zero(),
                hi: radius.clone().max(error.clone()),
            }
            .bounded()?;
        }
        Ok(error * &self.scale <= self.limit)
    }

    pub(super) fn shape(&mut self, f: &Frame, chain: &Chain) -> Check<()> {
        if matches!(f.node.name.as_str(), "circle" | "ellipse") {
            return self.ellipse(f, chain);
        }
        let a = segments(f, 0, self.times[0].1, self.fuel)?;
        let b = segments(f, 1, self.times[1].1, self.fuel)?;
        matching(&a, &b)?;
        if self.near_pose(chain, &a, &b)? {
            return Ok(());
        }
        for (i, (x, y)) in a.iter().zip(&b).enumerate() {
            let mut weights = vec![Q::one(); x.len()];
            if f.node.name == "rect" && x.len() == 3 {
                weights[2] = int(2);
            }
            let delta = x
                .iter()
                .zip(y)
                .map(|(a, b)| chain.delta(a, b, self.fuel))
                .collect::<Check<Vec<_>>>()?;
            let result = self.curve(&delta, &weights, 0, 0, 1 << 16);
            if let Some(u) = &self.parameter {
                let pair = [replay(x, &weights, u)?, replay(y, &weights, u)?];
                self.explain_point(chain, &pair, Some(i));
                return result;
            }
            result?;
        }
        Ok(())
    }
}
