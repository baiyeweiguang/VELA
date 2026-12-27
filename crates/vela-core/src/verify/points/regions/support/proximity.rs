//! Best-first subdivision of a pair of contour segments. Control boxes
//! certify a lower bound, evaluated points on the traces an upper bound.
//! The frontier keeps both children until their lower bound excludes them.
use super::*;
use serde_json::{json, Value};
use std::{cmp::Reverse, collections::BinaryHeap};

const DEN: i64 = 1 << 20;
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Piece {
    index: usize,
    param: [i64; 2],
    n: usize,
    points: [Box2; 4],
    bounds: Box2,
}
impl Piece {
    fn new(index: usize, param: [i64; 2], pts: &[Box2]) -> Self {
        let mut points = [[[0; 2]; 2]; 4];
        points[..pts.len()].copy_from_slice(pts);
        let mut bounds = pts[0];
        for p in &pts[1..] {
            for i in 0..2 {
                extend(&mut bounds[i], p[i]);
            }
        }
        Self {
            index,
            param,
            n: pts.len(),
            points,
            bounds,
        }
    }
    fn span(&self) -> i64 {
        if self.n == 1 || self.param[1] - self.param[0] <= 1 {
            return 0;
        }
        self.bounds.iter().map(|s| s[1] - s[0]).max().unwrap()
    }
    fn halves(&self) -> [Self; 2] {
        let (a, b) = split(&self.points[..self.n]);
        let [l, r] = self.param;
        let m = (l + r) / 2;
        [
            Self::new(self.index, [l, m], &a[..self.n]),
            Self::new(self.index, [m, r], &b[..self.n]),
        ]
    }
    // Near parallel curves, axis-aligned boxes can overlap after many
    // splits. The chord suggests a separating axis. Any integer direction
    // is sound since we project *all* control boxes, including their width.
    fn normal(&self) -> Option<(i64, i64)> {
        let chord = |i: usize| {
            let a = self.points[0][i];
            let b = self.points[self.n - 1][i];
            b[0] + b[1] - a[0] - a[1]
        };
        let (x, y) = (chord(0), chord(1));
        if x == 0 || y == 0 {
            return None;
        }
        // With |coordinate| ≤ 10^15, components ≤ 1024 keep projected
        // differences in i64 and their squares in i128.
        let scale = (x.abs().max(y.abs()) + 1023) / 1024;
        Some((-y / scale, x / scale))
    }
    fn projection(&self, axis: (i64, i64)) -> Span {
        let mut span = project(self.points[0], axis);
        for &p in &self.points[1..self.n] {
            extend(&mut span, project(p, axis));
        }
        span
    }
    fn gap(&self, b: &Self) -> i128 {
        let square = |a: Span, b: Span| i128::from((a[0] - b[1]).max(b[0] - a[1]).max(0)).pow(2);
        let mut best = square(self.bounds[0], b.bounds[0]) + square(self.bounds[1], b.bounds[1]);
        for axis @ (x, y) in [self.normal(), b.normal()].into_iter().flatten() {
            let d = square(self.projection(axis), b.projection(axis));
            best = best.max(d / i128::from(x * x + y * y));
        }
        best
    }
    fn ends(&self) -> [(i64, Box2); 2] {
        [
            (self.param[0], self.points[0]),
            (self.param[1], self.points[self.n - 1]),
        ]
    }
}
fn pieces(h: &Hull, p: &Part) -> Vec<Piece> {
    let mut start = 0;
    let mut out = vec![];
    let v = &h.controls;
    while start + 1 < v.len() {
        let d = p.degrees.get(out.len()).copied().unwrap_or(1);
        out.push(Piece::new(out.len(), [0, DEN], &v[start..=start + d]));
        start += d;
    }
    if p.closed && start > 0 {
        out.push(Piece::new(out.len(), [0, DEN], &[v[start], v[0]]));
    }
    if out.is_empty() {
        out.push(Piece::new(0, [0, DEN], v));
    }
    out
}

#[derive(Clone, Copy)]
struct Candidate {
    segment: usize,
    param: i64,
    point: Box2,
}
impl Candidate {
    fn json(self) -> Value {
        json!({"segment":self.segment,"parameter":self.param as f64/DEN as f64,
            "point":self.point.map(|[l,h]|(l+h) as f64/(2.0*SCALE as f64)),
            "bounds":self.point.map(|r|r.map(|x| (int(x)/int(SCALE)).to_string()))})
    }
}
fn farthest(p: Box2, q: Box2) -> i128 {
    (0..2)
        .map(|i| i128::from((p[i][1] - q[i][0]).max(q[i][1] - p[i][0])).pow(2))
        .sum()
}

impl Region {
    pub(in crate::verify) fn proximity(
        &self,
        other: &Self,
        fuel: &mut usize,
    ) -> Check<Option<(Range, Value)>> {
        let (Expr::Parts(x), Expr::Parts(y)) = (&*self.0, &*other.0) else {
            return Ok(None);
        };
        let ([a], [b]) = (x.as_slice(), y.as_slice()) else {
            return Ok(None);
        };
        if [a, b].iter().any(|p| {
            !p.boundary
                || p.compound != 1
                || p.arc.is_some()
                || p.uncertain_paint
                || p.points.len() > 256
        }) {
            return Ok(None);
        }
        let (Some(x), Some(y)) = (a.projected(fuel)?, b.projected(fuel)?) else {
            return Ok(None);
        };
        let left = pieces(x, a);
        let right = pieces(y, b);
        if left.len() * right.len() > 2048 {
            return Ok(None);
        }
        charge(fuel, left.len() * right.len() * 16)?;
        let mut queue = BinaryHeap::new();
        for p in &left {
            for q in &right {
                queue.push(Reverse((p.gap(q), *p, *q)));
            }
        }
        let mut hi = i128::MAX;
        let mut nearest = None;
        let mut steps = 0;
        let mut floor = 0;
        while let Some(Reverse((gap, p, q))) = queue.pop() {
            charge(fuel, 36)?;
            floor = gap.min(hi);
            if gap >= hi {
                break;
            }
            for (u, l) in p.ends() {
                for (v, r) in q.ends() {
                    let d = farthest(l, r);
                    if d < hi {
                        hi = d;
                        nearest = Some([
                            Candidate {
                                segment: p.index,
                                param: u,
                                point: l,
                            },
                            Candidate {
                                segment: q.index,
                                param: v,
                                point: r,
                            },
                        ]);
                    }
                }
            }
            steps += 1;
            // A limit only loosens the enclosure. The least remaining
            // lower bound still covers every unexamined parameter pair.
            if steps >= 768 || hi.isqrt() - gap.isqrt() <= 1000 || p.span().max(q.span()) == 0 {
                break;
            }
            if p.span() >= q.span() {
                for sub in p.halves() {
                    queue.push(Reverse((gap.max(sub.gap(&q)), sub, q)));
                }
            } else {
                for sub in q.halves() {
                    queue.push(Reverse((gap.max(p.gap(&sub)), p, sub)));
                }
            }
        }
        let Some(nearest) = nearest else {
            return Ok(None);
        };
        // Contours alone do not exclude containment of a filled region.
        // A strictly positive boundary gap plus an outside point on each
        // connected contour excludes containment throughout the slice.
        if floor > 0 && x.gap(y).is_zero() {
            for (p, h, other) in [(a, x, y), (b, y, x)] {
                if p.closed && !p.stroke_only {
                    charge(fuel, p.points.len() * 16)?;
                    if h.around(p, &other.controls[0]) != Some(0) {
                        floor = 0;
                        break;
                    }
                }
            }
        }
        let radii = &a.radius + &b.radius;
        let root = hi.isqrt();
        let bounds = Range {
            lo: (int(floor.isqrt()) / int(SCALE) - &radii).max(int(0)),
            hi: (int(root + i128::from(root * root < hi)) / int(SCALE) - &radii).max(int(0)),
        };
        Ok(Some((
            bounds,
            json!({"kind":"contour_pair","space":"SVG user units","points":nearest.map(Candidate::json),
            "radii":([a,b].map(|p|p.radius.to_string())),"steps":steps}),
        )))
    }
}
