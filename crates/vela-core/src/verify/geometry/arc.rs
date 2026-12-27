//! A round stroke on a circular SVG arc is a union of pen disks. The full
//! disk encloses it, but contact requires a witness on the actual sweep.
use super::*;
use crate::model::path_commands::Commands;

#[derive(Debug)]
pub(in crate::verify) struct Arc {
    pub radius: Q,
    start: Point,
    end: Point,
    large: bool,
    sweep: bool,
}

pub(super) fn read(data: &str, fuel: &mut usize) -> Check<Part> {
    charge(fuel, 64)?;
    let mut reader = Commands::new(data, 0);
    let mut values = vec![];
    let mut read = || {
        reader
            .next_with(|s| values.push(decimal(s)))
            .map_err(|_| "Invalid arc data")
    };
    let (Some(m), Some(a), None) = (read()?, read()?, read()?) else {
        return Err("Expected one circular arc after moveto".into());
    };
    if m.op != b'M' || a.op != b'A' {
        return Err("Expected one circular arc after moveto".into());
    }
    let [x, y, r, ry, _, large, sweep, u, v]: [Q; 9] = values
        .into_iter()
        .collect::<Check<Vec<_>>>()?
        .try_into()
        .map_err(|_| "Invalid arc coordinates")?;
    if r != ry || !r.is_positive() {
        return Err("Expected a circular arc with positive radius".into());
    }
    let (large, sweep) = (!large.is_zero(), !sweep.is_zero());
    let start = [x, y];
    let end = if a.relative {
        [&start[0] + u, &start[1] + v]
    } else {
        [u, v]
    };
    let half = [
        (&end[0] - &start[0]) / int(2),
        (&end[1] - &start[1]) / int(2),
    ];
    let length = dot(&half, &half);
    if length.is_zero() || length > r.pow(2) {
        return Err("Expected distinct arc endpoints within one diameter".into());
    }
    // SVG endpoint-to-center conversion for equal radii. Keep the square
    // root enclosed even if the center is irrational.
    let offset = Range::point((r.pow(2) - &length) / length)
        .bounded()?
        .sqrt()?;
    let normal = if large == sweep {
        [half[1].clone(), -&half[0]]
    } else {
        [-&half[1], half[0].clone()]
    };
    let axis = |i: usize| {
        let base = Range::point(&start[i] + &half[i]);
        base.op("+", &offset.op("*", &Range::point(normal[i].clone()))?)
    };
    let center = [axis(0)?, axis(1)?];
    let relative = |p: XY| -> Check<Point> {
        let [x, y] = p;
        Ok([
            Range::point(x).op("-", &center[0])?,
            Range::point(y).op("-", &center[1])?,
        ])
    };
    let arc = Arc {
        radius: r.clone(),
        start: relative(start)?,
        end: relative(end)?,
        large,
        sweep,
    };
    let mut part = Part::point(center);
    part.radius = r;
    part.arc = Some(Rc::new(arc));
    part.evidence.outer = true;
    part.evidence.boundary = false;
    Ok(part)
}

impl Arc {
    // The closest point is either the radial projection or an endpoint.
    // If the projection may cross a sweep boundary, the full circle gives
    // a lower bound and the nearer endpoint an upper bound.
    pub(super) fn distance(&self, center: &Point, p: &Point, outer: &Q) -> Check<Range> {
        let v = [p[0].op("-", &center[0])?, p[1].op("-", &center[1])?];
        let side = |a: &Point, b: &Point| -> Check<Range> {
            let cross = a[0].op("*", &b[1])?.op("-", &a[1].op("*", &b[0])?)?;
            if self.sweep {
                Ok(cross)
            } else {
                scalar(0).op("-", &cross)
            }
        };
        let a = side(&self.start, &v)?;
        let b = side(&v, &self.end)?;
        let inside = if self.large {
            a.lo.max(b.lo)
        } else {
            a.lo.min(b.lo)
        };
        let possible = if self.large {
            a.hi.max(b.hi)
        } else {
            a.hi.min(b.hi)
        };
        let mut d = dist2(center, p)?
            .sqrt()?
            .op("-", &Range::point(self.radius.clone()))?
            .abs();
        if inside.is_negative() {
            let start = dist2(&v, &self.start)?.sqrt()?;
            let end = dist2(&v, &self.end)?.sqrt()?;
            d.hi = start.hi.min(end.hi);
            if possible.is_negative() {
                d.lo = start.lo.min(end.lo);
            }
        }
        let pens = outer - &self.radius;
        Ok(Range {
            lo: (d.lo - &pens).max(int(0)),
            hi: (d.hi - pens).max(int(0)),
        })
    }
}
