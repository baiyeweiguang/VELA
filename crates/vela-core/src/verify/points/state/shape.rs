//! Corresponding Bézier segments are compared by bounding their difference
//! curve. Its control polygon proves an upper bound, never a counterexample.
use super::*;
use crate::model::path_commands::Commands;
type XY = [Q; 2];
#[derive(Clone, PartialEq)]
pub(super) struct Motion {
    pub position: XY,
    pub rate: XY,
}
impl Motion {
    fn read(f: &Frame, i: usize, x: &str, y: &str) -> Check<Self> {
        let pair = |d| -> Check<XY> { Ok([f.num(x, i, d)?, f.num(y, i, d)?]) };
        Ok(Self {
            position: pair(false)?,
            rate: pair(true)?,
        })
    }
}
type Segment = Vec<XY>;
type Parse = fn(&str, &mut usize) -> Check<Vec<Segment>>;

pub(in crate::verify::points) fn path(s: &str, fuel: &mut usize) -> Check<Vec<Segment>> {
    path_with_signature(s, fuel, &mut Vec::new())
}

pub(in crate::verify::points) fn path_with_signature(
    s: &str,
    fuel: &mut usize,
    signature: &mut Vec<(u8, bool)>,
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
fn matching(a: &[Segment], b: &[Segment]) -> Check<()> {
    if a.len() != b.len() || a.iter().zip(b).any(|(x, y)| x.len() != y.len()) {
        return Err("Path segment correspondence is unknown".into());
    }
    Ok(())
}
fn segments(f: &Frame, i: usize, rate: bool, fuel: &mut usize) -> Check<Vec<Segment>> {
    let xy = |x, y| -> Check<XY> { Ok([f.num(x, i, rate)?, f.num(y, i, rate)?]) };
    match f.node.name.as_str() {
        "line" => Ok(vec![vec![xy("x1", "y1")?, xy("x2", "y2")?]]),
        "rect" => {
            if f.has("rx") || f.has("ry") {
                return Err("Changing rounded rectangles are unsupported".into());
            }
            let [x, y] = xy("x", "y")?;
            let [w, h] = xy("width", "height")?;
            Ok(vec![
                vec![[x.clone(), y.clone()], [&x + &w, y.clone()]],
                vec![[x.clone(), &y + &h], [x + w, y + h]],
            ])
        }
        _ => {
            let (key, parse): (&str, Parse) = if f.node.name == "path" {
                ("d", path)
            } else {
                ("points", points)
            };
            let Sample(a, b, u, du) = f.value(key, i, "");
            let mut start = parse(a, fuel)?;
            if rate && du.is_zero() {
                for x in start.iter_mut().flatten().flatten() {
                    *x = Q::zero()
                }
            } else if rate || !u.is_zero() {
                let end = parse(b, fuel)?;
                matching(&start, &end)?;
                for (x, y) in start
                    .iter_mut()
                    .flatten()
                    .flatten()
                    .zip(end.iter().flatten().flatten())
                {
                    let d = y - &*x;
                    if rate {
                        *x = d * &du
                    } else {
                        *x += d * &u
                    }
                }
            }
            Ok(start)
        }
    }
}
fn squared(p: &Point) -> Check<Range> {
    p[0].op("^", &scalar(2))?
        .op("+", &p[1].op("^", &scalar(2))?)
}
fn midpoint(a: &Point, b: &Point) -> Check<Point> {
    let mid = |i: usize| a[i].op("+", &b[i])?.op("/", &scalar(2));
    Ok([mid(0)?, mid(1)?])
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
        let local = points.each_ref().map(|p| p.position.each_ref().map(show));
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
    fn curve(&mut self, v: &[Point], depth: usize, start: u32, end: u32) -> Check<()> {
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
        let (mut l, mut r) = (vec![], vec![]);
        while !row.is_empty() {
            l.push(row[0].clone());
            r.push(row.last().unwrap().clone());
            row = row
                .windows(2)
                .map(|p| midpoint(&p[0], &p[1]))
                .collect::<Check<_>>()?;
        }
        r.reverse();
        let mid = (start + end) / 2;
        self.curve(&l, depth + 1, start, mid)?;
        if self.failure.is_none() {
            self.curve(&r, depth + 1, mid, end)?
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
                // An omitted axis follows the other axis (including its rate)
                // until its own animation becomes active, and again after removal.
                Motion::read(
                    f,
                    i,
                    if f.active("rx", i) { "rx" } else { "ry" },
                    if f.active("ry", i) { "ry" } else { "rx" },
                )?
            };
            radii.push(r);
        }
        let d = chain.delta(&center[0], &center[1], self.fuel)?;
        let mut cols = vec![];
        for j in 0..2 {
            for sign in [1, -1] {
                let mut p = center.clone();
                for i in 0..2 {
                    p[i].position[j] += int(sign) * &radii[i].position[j];
                    p[i].rate[j] += int(sign) * &radii[i].rate[j];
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
    fn near_pose(&mut self, chain: &Chain, a: &[Segment], b: &[Segment]) -> Check<bool> {
        if self.velocity
            || self.limit.is_zero()
            || chain
                .steps
                .iter()
                .any(|s| !matches!(s.track.kind, Kind::Rotate | Kind::Translate))
        {
            return Ok(false);
        }
        let length = |p: &[Q]| p[0].abs() + p[1].abs();
        let delta = |x: &[Q], y: &[Q]| (&x[0] - &y[0]).abs() + (&x[1] - &y[1]).abs();
        let mut error = Q::zero();
        let mut radius = Q::zero();
        for (x, y) in a.iter().flatten().zip(b.iter().flatten()) {
            charge(self.fuel, 2)?;
            error = error.max(delta(x, y));
            radius = radius.max(length(y));
        }
        for step in chain.steps.iter().rev() {
            let [x, y] = &step.rows;
            if step.track.kind == Kind::Translate {
                radius += length(y);
                error += delta(x, y);
            } else {
                let pivot = length(&y[1..]);
                let gap = (&x[0] - &y[0]).abs();
                let radians = gap.clone().min(int(360) - gap) * trajectory::pi().hi / int(180);
                error += radians * (&radius + &pivot) + int(2) * delta(&x[1..], &y[1..]);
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
        let a = segments(f, 0, false, self.fuel)?;
        let b = segments(f, 1, false, self.fuel)?;
        let rates = if self.velocity {
            let da = segments(f, 0, true, self.fuel)?;
            let db = segments(f, 1, true, self.fuel)?;
            matching(&a, &da)?;
            matching(&b, &db)?;
            Some([da, db])
        } else {
            None
        };
        matching(&a, &b)?;
        if self.near_pose(chain, &a, &b)? {
            return Ok(());
        }
        for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() {
            let point = |k: usize, side: usize| Motion {
                position: if side == 0 {
                    x[k].clone()
                } else {
                    y[k].clone()
                },
                rate: rates
                    .as_ref()
                    .map_or_else(|| [Q::zero(), Q::zero()], |r| r[side][i][k].clone()),
            };
            let delta = (0..x.len())
                .map(|k| chain.delta(&point(k, 0), &point(k, 1), self.fuel))
                .collect::<Check<Vec<_>>>()?;
            let result = self.curve(&delta, 0, 0, 1 << 16);
            if let Some(u) = self.parameter.clone() {
                // Reconstruct the corresponding point on the original curve,
                // not an off-curve control point.
                let pair = [0, 1].map(|side| {
                    let mut row = (0..x.len()).map(|k| point(k, side)).collect::<Vec<_>>();
                    let lerp =
                        |a: &XY, b: &XY| std::array::from_fn(|j| &a[j] + (&b[j] - &a[j]) * &u);
                    for n in (1..row.len()).rev() {
                        for j in 0..n {
                            row[j] = Motion {
                                position: lerp(&row[j].position, &row[j + 1].position),
                                rate: lerp(&row[j].rate, &row[j + 1].rate),
                            };
                        }
                    }
                    row.remove(0)
                });
                self.explain_point(chain, &pair, Some(i));
                return result;
            }
            result?;
        }
        Ok(())
    }
}
