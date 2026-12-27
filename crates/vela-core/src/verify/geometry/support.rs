//! Cheap separating axes for moving shapes. Enclose each projection of each
//! Bézier, including its implicit closing edge. The extrema also bound the
//! interior, regardless of winding. A positive gap is a certificate, while
//! a negative gap says nothing about collision.
use super::*;
mod proximity;
use num_traits::ToPrimitive;

const AXES: [(i64, i64); 16] = [
    (1, 0),
    (0, 1),
    (1, 1),
    (1, -1),
    (1, 2),
    (1, -2),
    (2, 1),
    (2, -1),
    (1, 3),
    (1, -3),
    (3, 1),
    (3, -1),
    (2, 3),
    (2, -3),
    (3, 2),
    (3, -2),
];
const SCALE: i64 = 1_000_000;
type Span = [i64; 2];

#[derive(Clone, Debug)]
pub(super) struct Hull {
    axes: [Span; AXES.len()],
    controls: Vec<[Span; 2]>,
    samples: Vec<[Span; 2]>,
}

// Round outwards to millionths. The range check leaves space for the largest
// signed dot product, midpoint sums and gap squares (computed in i128).
fn bounds(r: &Range) -> Option<Span> {
    let scale = int(SCALE);
    let lo = (&r.lo * &scale).floor().to_integer().to_i64()?;
    let hi = (&r.hi * scale).ceil().to_integer().to_i64()?;
    (lo >= -1_000_000_000_000_000 && hi <= 1_000_000_000_000_000).then_some([lo, hi])
}

fn extend(span: &mut Span, p: Span) {
    span[0] = span[0].min(p[0]);
    span[1] = span[1].max(p[1]);
}

fn half(a: Span, b: Span) -> Span {
    [(a[0] + b[0]) >> 1, (a[1] + b[1] + 1) >> 1]
}
fn enclose(span: &mut Span, controls: &[Span], depth: usize) {
    extend(span, controls[0]);
    extend(span, *controls.last().unwrap());
    if controls[1..controls.len() - 1]
        .iter()
        .all(|[a, b]| *a >= span[0] && *b <= span[1])
    {
        return;
    }
    if depth == 0 {
        for &p in controls {
            extend(span, p);
        }
        return;
    }
    // de Casteljau, split at one half. Signed shifts round down.
    let n = controls.len();
    let mut left = [[0; 2]; 4];
    let mut right = [[0; 2]; 4];
    left[..n].copy_from_slice(controls);
    for k in 0..n {
        right[n - 1 - k] = left[n - 1];
        for j in (k + 1..n).rev() {
            left[j] = half(left[j - 1], left[j]);
        }
    }
    enclose(span, &left[..n], depth - 1);
    enclose(span, &right[..n], depth - 1);
}

type Box2 = [Span; 2];

fn project([x, y]: Box2, (a, b): (i64, i64)) -> Span {
    let i = usize::from(a < 0);
    let j = usize::from(b < 0);
    [a * x[i] + b * y[j], a * x[1 - i] + b * y[1 - j]]
}

fn split(points: &[Box2]) -> ([Box2; 4], [Box2; 4]) {
    let n = points.len();
    let mut left = [[[0; 2]; 2]; 4];
    let mut right = left;
    left[..n].copy_from_slice(points);
    for k in 0..n {
        right[n - 1 - k] = left[n - 1];
        for j in (k + 1..n).rev() {
            left[j] = std::array::from_fn(|i| half(left[j - 1][i], left[j][i]));
        }
    }
    (left, right)
}

// Near parallel curves, axis-aligned boxes can overlap after many
// splits. The chord suggests a separating axis. Any integer direction
// is sound since we project *all* control boxes, including their width.
fn normal(a: Box2, b: Box2) -> Option<(i64, i64)> {
    let chord = |i: usize| {
        let a = a[i];
        let b = b[i];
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
type Strips = [((i64, i64), Span)];

// Replace each piece by its chord only when its entire control box misses
// the query box. This homotopy preserves winding even for moving curves.
// Lower corners are then valid representatives of all interval vertices.
// A connected enclosure of the entire subject lies in a single winding
// cell if every boundary piece misses it. The point is a representative
// of that enclosure. A separating projection certifies a miss even if
// both coordinate projections overlap, e.g. along a sloping edge.
fn winding(row: &[Box2], point: &Box2, strips: Option<&Strips>, depth: usize) -> Option<i32> {
    let n = row.len();
    if (0..2).any(|i| {
        row.iter().all(|v| v[i][0] > point[i][1]) || row.iter().all(|v| v[i][1] < point[i][0])
    }) && strips.is_none_or(|spans| {
        spans.iter().any(|&(axis, [lo, hi])| {
            row.iter().all(|&p| project(p, axis)[1] < lo)
                || row.iter().all(|&p| project(p, axis)[0] > hi)
        })
    }) {
        let x = point[0][0];
        let y = point[1][0];
        let (a, b) = (row[0], row[n - 1]);
        if a[0][0] > x && b[0][0] > x {
            return Some(i32::from(b[1][0] > y) - i32::from(a[1][0] > y));
        }
        return Some(0);
    }
    if depth == 0 {
        return None;
    }
    let (l, r) = split(row);
    Some(winding(&l[..n], point, strips, depth - 1)? + winding(&r[..n], point, strips, depth - 1)?)
}

impl Hull {
    fn new(p: &Part) -> Option<Self> {
        let pts = p
            .points
            .iter()
            .map(|[x, y]| Some([bounds(x)?, bounds(y)?]))
            .collect::<Option<Vec<_>>>()?;
        let mut row = Vec::with_capacity(pts.len());
        let axes = AXES.map(|axis| {
            row.clear();
            row.extend(pts.iter().map(|p| project(*p, axis)));
            let mut span = row[0];
            if p.degrees.is_empty() {
                for &pt in &row {
                    extend(&mut span, pt);
                }
            } else {
                let mut i = 0;
                for &d in &p.degrees {
                    enclose(&mut span, &row[i..=i + d], 6);
                    i += d;
                }
            }
            span
        });
        let mut samples = vec![pts[0]];
        if p.degrees.is_empty() {
            samples.extend(pts.iter().skip(1).copied());
        } else {
            let mut i = 0;
            for &d in &p.degrees {
                let (l, _) = split(&pts[i..=i + d]);
                samples.push(l[d]);
                i += d;
                samples.push(pts[i]);
            }
        }
        Some(Self {
            axes,
            controls: pts,
            samples,
        })
    }

    fn around(&self, p: &Part, point: &Box2) -> Option<i32> {
        self.encloses(p, point, None)
    }
    fn encloses(&self, p: &Part, point: &Box2, strips: Option<&Strips>) -> Option<i32> {
        let w = if p.degrees.is_empty() {
            self.controls.len() - 1
        } else {
            p.degrees.len()
        };
        let mut count = 0;
        let mut offset = 0;
        for k in 0..w {
            let d = if p.degrees.is_empty() {
                1
            } else {
                p.degrees[k]
            };
            count += winding(&self.controls[offset..=offset + d], point, strips, 10)?;
            offset += d;
        }
        count += winding(
            &[self.controls[offset], self.controls[0]],
            point,
            strips,
            10,
        )?;
        Some(count)
    }
    fn gap(&self, b: &Self) -> Q {
        let (mut best, mut length) = (0i128, 1i128);
        for (i, (x, y)) in AXES.into_iter().enumerate() {
            let [lo, hi] = self.axes[i];
            let [l, h] = b.axes[i];
            let gap = i128::from((lo - h).max(l - hi).max(0));
            let norm = i128::from(x * x + y * y);
            if gap * gap * length > best * norm {
                best = gap * gap;
                length = norm;
            }
        }
        int((best / length).isqrt()) / int(SCALE)
    }
}

impl Part {
    fn projected(&self, fuel: &mut usize) -> Check<Option<&Hull>> {
        if self.support.get().is_none() {
            charge(fuel, AXES.len().saturating_mul(self.points.len()))?;
        }
        Ok(self.support.get_or_init(|| Hull::new(self)).as_ref())
    }
    pub(super) fn winding_number(&self, pt: &Point, fuel: &mut usize) -> Check<i32> {
        let h = self
            .projected(fuel)?
            .ok_or("Contour outside projection budget")?;
        charge(fuel, self.points.len() * 16)?;
        let coord = |r: &Range| bounds(r).ok_or("Point outside projection budget");
        h.around(self, &[coord(&pt[0])?, coord(&pt[1])?])
            .ok_or_else(|| "Bounds overlap".into())
    }

    pub(super) fn contour_contains(&self, subject: &Self, fuel: &mut usize) -> Check<bool> {
        let (Some(hull), Some(inner)) = (self.projected(fuel)?, subject.projected(fuel)?) else {
            return Err("Contour outside projection budget".into());
        };
        let radius = bounds(&Range::point(subject.radius.clone()))
            .ok_or("Radius outside projection budget")?[1];
        let mut strips: Vec<_> = AXES.into_iter().zip(inner.axes).collect();
        for (a, b) in inner
            .controls
            .iter()
            .zip(inner.controls.iter().cycle().skip(1))
            .take(16)
        {
            if let Some(axis) = normal(*a, *b) {
                let mut span = project(*a, axis);
                for p in &inner.controls {
                    extend(&mut span, project(*p, axis));
                }
                strips.push((axis, span));
            }
        }
        for &mut ((x, y), ref mut span) in &mut strips {
            let pad = radius * (x.abs() + y.abs());
            span[0] -= pad;
            span[1] += pad;
        }
        charge(
            fuel,
            (self.points.len() * 16 + inner.controls.len()) * strips.len(),
        )?;
        if hull
            .encloses(self, &inner.samples[0], Some(&strips))
            .is_some_and(|w| w != 0)
        {
            return Ok(true);
        }
        // Only an actual point of the subject can refute inclusion. The
        // extrema of an enclosing strip need not belong to the subject.
        if subject.evidence.boundary && !subject.evidence.uncertain_paint {
            let midpoints = inner
                .controls
                .iter()
                .zip(inner.controls.iter().cycle().skip(1))
                .take(if subject.degrees.is_empty() {
                    inner.controls.len() - usize::from(!subject.closed)
                } else {
                    0
                })
                .map(|(l, r)| [half(l[0], r[0]), half(l[1], r[1])]);
            for point in inner.samples.iter().copied().chain(midpoints).take(32) {
                charge(fuel, self.points.len() * 16)?;
                if hull.around(self, &point) == Some(0) {
                    return Ok(false);
                }
            }
        }
        Err("Bounds overlap".into())
    }

    pub(super) fn curve_distance(&self, b: &Self, fuel: &mut usize) -> Check<Option<Range>> {
        let (Some(x), Some(y)) = (self.projected(fuel)?, b.projected(fuel)?) else {
            return Ok(None);
        };
        let radii = &self.radius + &b.radius;
        let lo = (x.gap(y) - &radii).max(int(0));
        if lo.is_zero() {
            for (container, hull, subject, pts) in [(self, x, b, y), (b, y, self, x)] {
                if let Some(arc) = &container.arc {
                    if subject.evidence.boundary {
                        for sample in pts.samples.iter().take(32) {
                            charge(fuel, 32)?;
                            let p = sample.map(|[lo, hi]| Range {
                                lo: int(lo) / int(SCALE),
                                hi: int(hi) / int(SCALE),
                            });
                            // A contour sample is a real pen center. Test
                            // the sweep only if it can reach the outer disk.
                            let center = &container.points[0];
                            if dist2(center, &p)?.hi <= radii.pow(2)
                                && arc.distance(center, &p, &radii)?.hi.is_zero()
                            {
                                return Ok(Some(scalar(0)));
                            }
                        }
                    }
                }
                if container.solid() && subject.evidence.boundary {
                    for pt in pts.samples.iter().take(8) {
                        charge(fuel, container.points.len() * 16)?;
                        if hull.around(container, pt).is_some_and(|w| w != 0) {
                            return Ok(Some(scalar(0)));
                        }
                    }
                }
            }
        }
        let upper = |a: &Box2, b: &Box2| {
            let d = |i: usize| i128::from((a[i][1] - b[i][0]).max(b[i][1] - a[i][0]));
            d(0).pow(2) + d(1).pow(2)
        };
        // Only a point guaranteed to lie on the trace (or a disk centre)
        // can tighten the upper bound. Limit pair work on detailed paths.
        let certified = self.evidence.boundary && b.evidence.boundary;
        let mut hi = upper(&[x.axes[0], x.axes[1]], &[y.axes[0], y.axes[1]]);
        if certified {
            charge(fuel, x.samples.len().min(32) * y.samples.len().min(32))?;
            for a in x.samples.iter().take(32) {
                for b in y.samples.iter().take(32) {
                    hi = hi.min(upper(a, b));
                }
            }
        }
        let root = hi.isqrt();
        let upper = int(root + i128::from(root * root < hi)) / int(SCALE);
        let hi = if certified {
            (upper - radii).max(int(0))
        } else {
            upper + radii
        };
        Ok(Some(Range { lo, hi }))
    }

    pub(super) fn box_contains(&self, a: &Self, fuel: &mut usize) -> Check<Option<bool>> {
        if !self.closed || !self.radius.is_zero() || !self.fixed() || self.points.len() != 4 {
            return Ok(None);
        }
        let [p, q, r, s] = self.points.as_slice() else {
            unreachable!()
        };
        if p[0].lo != s[0].lo
            || q[0].lo != r[0].lo
            || p[1].lo != q[1].lo
            || r[1].lo != s[1].lo
            || p[0].lo >= r[0].lo
            || p[1].lo >= r[1].lo
        {
            return Ok(None);
        }
        let limits: [Range; 2] = std::array::from_fn(|i| Range {
            lo: &p[i].lo + &a.radius,
            hi: &r[i].lo - &a.radius,
        });
        if a.points.iter().all(|pt| {
            pt.iter()
                .zip(&limits)
                .all(|(axis, l)| axis.lo >= l.lo && axis.hi <= l.hi)
        }) {
            return Ok(Some(true));
        }
        if !a.degrees.is_empty() {
            if let Some(h) = a.projected(fuel)? {
                if limits.iter().enumerate().all(|(i, l)| {
                    int(h.axes[i][0]) >= &l.lo * int(SCALE)
                        && int(h.axes[i][1]) <= &l.hi * int(SCALE)
                }) {
                    return Ok(Some(true));
                }
            }
        }
        if !a.evidence.uncertain_paint
            && (0..2).any(|i| {
                a.points.iter().all(|pt| &pt[i].hi + &a.radius < p[i].lo)
                    || a.points.iter().all(|pt| &pt[i].lo - &a.radius > r[i].lo)
            })
        {
            return Ok(Some(false));
        }
        // Only real contour points may refute containment. A control point
        // outside the frame, or an overestimate of a join, cannot.
        if a.evidence.boundary {
            let outside = |pt: &Point| {
                pt.iter()
                    .zip(&limits)
                    .any(|(x, l)| x.hi < l.lo || x.lo > l.hi)
            };
            if a.degrees.is_empty() {
                if a.points.iter().any(outside) {
                    return Ok(Some(false));
                }
            } else {
                let mut i = 0;
                for &d in &a.degrees {
                    let mut row = a.points[i..=i + d].to_vec();
                    if outside(&row[0]) || outside(&row[d]) {
                        return Ok(Some(false));
                    }
                    for n in (1..=d).rev() {
                        for j in 0..n {
                            for axis in 0..2 {
                                row[j][axis] = row[j][axis]
                                    .op("+", &row[j + 1][axis])?
                                    .op("/", &scalar(2))?;
                            }
                        }
                    }
                    if outside(&row[0]) {
                        return Ok(Some(false));
                    }
                    i += d;
                }
            }
        }
        Err("Bounds overlap".into())
    }
}
