//! Extrusion with even-odd contours. Rings index the original point order,
//! so winding corrections and bridge endpoints never change vertex IDs.
use super::{array, indices, mesh, xyz, Context, Path2D, RANGE};
use crate::{space3d::ExactSum, Result, Value};
use std::cmp::Ordering;

type Point = [f64; 2];
type Ring = Vec<usize>;

// Each fast path uses at most five rounded operations along a term.
// The absolute floor also rejects differences affected by underflow.
fn separated(a: f64, b: f64) -> bool {
    (a - b).abs() > f64::MIN_POSITIVE.max(8. * f64::EPSILON * (a.abs() + b.abs()))
}

fn turn(a: Point, b: Point, c: Point) -> i32 {
    let l = (b[0] - a[0]) * (c[1] - a[1]);
    let r = (b[1] - a[1]) * (c[0] - a[0]);
    if separated(l, r) {
        return if l > r { 1 } else { -1 };
    }
    if (a[0] == b[0] && a[0] == c[0]) || (a[1] == b[1] && a[1] == c[1]) {
        return 0;
    }
    let mut det = ExactSum::<2>::default();
    for i in 0..2 {
        let sign = if i == 0 { 1 } else { -1 };
        det.add_product(a[i], b[1 - i], sign);
        det.add_product(b[i], c[1 - i], sign);
        det.add_product(c[i], a[1 - i], sign);
    }
    det.sign()
}

fn compare_distance(a: Point, b: Point, h: Point) -> Ordering {
    let squared = |p: Point| {
        let x = p[0] - h[0];
        let y = p[1] - h[1];
        x * x + y * y
    };
    let da = squared(a);
    let db = squared(b);
    if separated(da, db) {
        return if da < db {
            Ordering::Less
        } else {
            Ordering::Greater
        };
    }
    let mut delta = ExactSum::<2>::default();
    for i in 0..2 {
        delta.add_product(a[i], a[i], 1);
        delta.add_product(b[i], b[i], -1);
        delta.add_product(a[i], h[i], -2);
        delta.add_product(b[i], h[i], 2);
    }
    delta.sign().cmp(&0)
}

fn intersect(a: Point, b: Point, c: Point, d: Point) -> bool {
    for i in 0..2 {
        if a[i].max(b[i]) < c[i].min(d[i]) || c[i].max(d[i]) < a[i].min(b[i]) {
            return false;
        }
    }
    turn(a, b, c) * turn(a, b, d) <= 0 && turn(c, d, a) * turn(c, d, b) <= 0
}

fn corner(ring: &[usize], i: usize) -> (usize, usize, usize) {
    let n = ring.len();
    (ring[(i + n - 1) % n], ring[i], ring[(i + 1) % n])
}

// Coordinates are finite by construction. Ordinary float comparison also
// treats +0 and -0 as the same position when rejecting duplicate points.
fn compare_points(a: &Point, b: &Point) -> Ordering {
    a.partial_cmp(b).expect("finite point")
}

#[derive(Default)]
struct Contours {
    xy: Vec<Point>,
    rings: Vec<Ring>,
    caps: Vec<Ring>,
}

impl Contours {
    fn add_ring(
        &mut self,
        ctx: &mut Context<'_>,
        count: usize,
        point: impl Fn(&Context<'_>, usize) -> Result<Point>,
    ) -> Result<()> {
        if count < 3 {
            return Err(ctx.error("Each extrude contour needs at least three points", "E_TYPE"));
        }
        let start = self.xy.len();
        ctx.capacity(3 * (start + count - 1), 0)?;
        ctx.charge(count, 160 * count)?;
        for i in 0..count {
            self.xy.push(point(ctx, i)?);
        }
        if self.xy.last() == self.xy.get(start) {
            self.xy.pop();
        }
        let n = self.xy.len() - start;
        if n < 3 {
            return Err(ctx.error(
                "Each extrude contour needs at least three distinct points",
                "E_TYPE",
            ));
        }
        ctx.charge(4 * n * (2 * start + n), 1024 * n)?;
        self.rings.push((start..self.xy.len()).collect());
        Ok(())
    }

    fn read(&mut self, ctx: &mut Context<'_>, profile: &Value) -> Result<()> {
        if let Some(list) = array(profile).filter(|list| !list.is_empty()) {
            let nested =
                array(&list[0]).is_some_and(|row| matches!(row.first(), Some(Value::Array(_))));
            if nested {
                for ring in list.iter() {
                    let points = array(ring).ok_or_else(|| {
                        ctx.error("Each extrude contour needs at least three points", "E_TYPE")
                    })?;
                    self.add_ring(ctx, points.len(), |ctx, i| ctx.point(&points[i]))?;
                }
            } else {
                self.add_ring(ctx, list.len(), |ctx, i| ctx.point(&list[i]))?;
            }
            return Ok(());
        }
        let at = ctx.at;
        let parsed;
        let path=match profile{
            Value::Str(data)=>{
                parsed=Path2D::parse(ctx.vm,data,at)?;
                &parsed
            },
            Value::Path2D(path)=>path.metrics(ctx.vm,at)?,
            _=>return Err(ctx.error("extrude expects a nonempty point sequence, an array of contours or a closed SVG path","E_TYPE")),
        };
        path.rings(ctx.vm, at, |vm, ring| {
            self.add_ring(&mut Context { vm, at }, ring.len(), |ctx, i| {
                if !ring[i].iter().all(|p| p.abs() <= 1e24) {
                    return Err(ctx.error(RANGE, "E_TYPE"));
                }
                Ok(ring[i])
            })
        })
    }

    fn orient(&self, a: usize, b: usize, c: usize) -> i32 {
        turn(self.xy[a], self.xy[b], self.xy[c])
    }

    fn inside(&self, p: usize, ring: &[usize]) -> bool {
        let mut odd = false;
        let mut a = ring[ring.len() - 1];
        let xy = &self.xy;
        for &b in ring {
            if (xy[a][1] > xy[p][1]) != (xy[b][1] > xy[p][1]) {
                odd ^= (self.orient(a, b, p) > 0) == (xy[b][1] > xy[a][1]);
            }
            a = b;
        }
        odd
    }

    fn validate(&self, ctx: &mut Context<'_>) -> Result<()> {
        let xy = &self.xy;
        let mut sorted = xy.clone();
        sorted.sort_unstable_by(compare_points);
        if sorted.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(ctx.error("extrude contour vertices repeat or touch", "E_TYPE"));
        }
        let mut edges = Vec::with_capacity(xy.len());
        for ring in &self.rings {
            for i in 0..ring.len() {
                let (a, b, c) = corner(ring, i);
                if self.orient(a, b, c) == 0
                    && !((xy[a] < xy[b] && xy[b] < xy[c]) || (xy[c] < xy[b] && xy[b] < xy[a]))
                {
                    return Err(ctx.error(
                        "extrude contour contains backtracking or overlapping edges",
                        "E_TYPE",
                    ));
                }
                edges.push((a, b));
            }
        }
        for (i, &(a, b)) in edges.iter().enumerate() {
            ctx.charge(1, 0)?;
            for &(c, d) in &edges[..i] {
                if a != c && a != d && b != c && b != d && intersect(xy[a], xy[b], xy[c], xy[d]) {
                    return Err(ctx.error(
                        "extrude does not support self-intersecting, crossing or touching contours",
                        "E_TYPE",
                    ));
                }
            }
        }
        Ok(())
    }

    fn rightmost(&self, ring: &[usize]) -> usize {
        let mut k = 0;
        for i in 1..ring.len() {
            if self.xy[ring[i]] > self.xy[ring[k]] {
                k = i;
            }
        }
        k
    }

    fn normalize(&mut self) -> Vec<usize> {
        let levels: Vec<_> = self
            .rings
            .iter()
            .enumerate()
            .map(|(i, ring)| {
                self.rings
                    .iter()
                    .enumerate()
                    .filter(|(j, other)| i != *j && self.inside(ring[0], other))
                    .count()
            })
            .collect();
        for (i, &level) in levels.iter().enumerate() {
            // The lexicographic maximum of a simple ring is a strict convex
            // corner once backtracking has been rejected.
            let ring = &self.rings[i];
            let (a, b, c) = corner(ring, self.rightmost(ring));
            let ccw = self.orient(a, b, c) > 0;
            if ccw != (level % 2 == 0) {
                self.rings[i].reverse();
            }
        }
        levels
    }

    fn bridge(
        &self,
        ctx: &mut Context<'_>,
        shell: &mut Ring,
        hole: &[usize],
        j: usize,
    ) -> Result<()> {
        let xy = &self.xy;
        let h = hole[j];
        let n = shell.len();
        let bits = (usize::BITS - n.leading_zeros()) as usize;
        ctx.charge(n * bits, 256 * n)?;
        let mut candidates: Vec<_> = (0..n).filter(|&i| xy[shell[i]][0] > xy[h][0]).collect();
        candidates.sort_by(|&i, &k| compare_distance(xy[shell[i]], xy[shell[k]], xy[h]));
        for i in candidates {
            let (a, b, c) = corner(shell, i);
            let left = self.orient(a, b, h) > 0;
            let right = self.orient(b, c, h) > 0;
            let visible = if self.orient(a, b, c) > 0 {
                left && right
            } else {
                left || right
            };
            if !visible {
                continue;
            }
            ctx.charge(4 * n, 0)?;
            let mut u = shell[n - 1];
            let mut blocked = false;
            for &v in shell.iter() {
                if b != u && b != v && intersect(xy[h], xy[b], xy[u], xy[v]) {
                    blocked = true;
                    break;
                }
                u = v;
            }
            if blocked {
                continue;
            }
            let chord = hole[j..]
                .iter()
                .chain(&hole[..=j])
                .copied()
                .chain(std::iter::once(b));
            shell.splice(i + 1..i + 1, chord);
            return Ok(());
        }
        Err(ctx.error("extrude could not connect a hole to the boundary", "E_TYPE"))
    }

    fn triangulate(&mut self, ctx: &mut Context<'_>, mut work: Ring) -> Result<()> {
        let convex = (0..work.len()).all(|i| {
            let (a, b, c) = corner(&work, i);
            self.orient(a, b, c) >= 0
        });
        if convex {
            self.caps.push(work);
            return Ok(());
        }
        'clip: while work.len() >= 3 {
            for i in 0..work.len() {
                let (a, b, c) = corner(&work, i);
                if self.orient(a, b, c) <= 0 {
                    continue;
                }
                ctx.charge(4 * work.len(), 0)?;
                if work.iter().any(|&p| {
                    p != a
                        && p != b
                        && p != c
                        && self.orient(a, b, p) >= 0
                        && self.orient(b, c, p) >= 0
                        && self.orient(c, a, p) >= 0
                }) {
                    continue;
                }
                self.caps.push(vec![a, b, c]);
                work.remove(i);
                continue 'clip;
            }
            return Err(ctx.error("extrude could not triangulate the contour", "E_TYPE"));
        }
        Ok(())
    }

    fn make_caps(&mut self, ctx: &mut Context<'_>, levels: &[usize]) -> Result<()> {
        let n = self.xy.len();
        ctx.capacity(3 * n, 3 * n)?;
        ctx.charge(3 * n, 384 * n)?;
        for (i, &level) in levels.iter().enumerate() {
            if level % 2 != 0 {
                continue;
            }
            let mut shell = self.rings[i].clone();
            // Bridge holes from right to left so an unprocessed hole cannot
            // cross the segment to a shell vertex strictly to its right.
            let mut holes = Vec::new();
            for (j, ring) in self.rings.iter().enumerate() {
                if levels[j] == level + 1 && self.inside(ring[0], &shell) {
                    holes.push((j, self.rightmost(ring)));
                }
            }
            let right = |&(j, k): &(usize, usize)| &self.xy[self.rings[j][k]];
            holes.sort_unstable_by(|a, b| compare_points(right(b), right(a)));
            for (j, k) in holes {
                self.bridge(ctx, &mut shell, &self.rings[j], k)?;
            }
            self.triangulate(ctx, shell)?;
        }
        Ok(())
    }

    fn build_mesh(&self, ctx: &mut Context<'_>, depth: f64) -> Result<Value> {
        let n = self.xy.len();
        ctx.reserve(2 * n, n + 2 * self.caps.len())?;
        let mut vertices = Vec::with_capacity(2 * n);
        let mut faces = Vec::with_capacity(n + 2 * self.caps.len());
        let mut edges = Vec::with_capacity(3 * n);
        for z in [0., depth] {
            for &[x, y] in &self.xy {
                vertices.push(xyz([x, y, z]));
            }
        }
        for cap in &self.caps {
            faces.push(Value::array(
                cap.iter().rev().map(|&i| Value::Num(i as f64)).collect(),
            ));
            faces.push(Value::array(
                cap.iter().map(|&i| Value::Num((i + n) as f64)).collect(),
            ));
        }
        // Only contour segments and their verticals are physical edges.
        // Triangulation diagonals and bridges belong exclusively to the caps.
        for ring in &self.rings {
            let mut i = ring[ring.len() - 1];
            for &j in ring {
                faces.push(indices(&[i, j, j + n, i + n]));
                edges.push(indices(&[i, j]));
                edges.push(indices(&[i + n, j + n]));
                edges.push(indices(&[i, i + n]));
                i = j;
            }
        }
        Ok(mesh(vertices, faces, Some(edges)))
    }
}

pub(super) fn extrude(ctx: &mut Context<'_>, args: &[Value]) -> Result<Value> {
    ctx.arity(args, "extrude", 2, 2)?;
    let depth = ctx.positive(&args[1])?;
    let mut contours = Contours::default();
    contours.read(ctx, &args[0])?;
    contours.validate(ctx)?;
    let levels = contours.normalize();
    contours.make_caps(ctx, &levels)?;
    contours.build_mesh(ctx, depth)
}
