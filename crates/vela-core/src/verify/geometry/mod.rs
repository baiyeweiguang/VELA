//! Closed geometric regions in root user units. Only use enclosures in
//! directions where they imply the claim. An overlapping enclosure is not a
//! collision witness. Boolean combinations retain boundaries (including holes).
use crate::verify::artifact::{dot, sub, Point as XY};
use crate::verify::{animation::*, diagnostic::Trace, number::*, svg::*, trajectory, Check};
use crate::Node;
use num_traits::Signed;
use num_traits::Zero;
use std::rc::Rc;
use std::{cell::OnceCell, collections::HashMap};

mod arc;
mod ink;
pub(super) use ink::{uncertain_area, unfilled, PaintKind};
mod contours;
pub(super) mod decode;
mod support;
pub(super) use contours::Contours;
mod bounds;
mod sets;

#[derive(Clone, Debug)]
pub(super) struct Part {
    pub(super) points: Vec<Point>,
    pub(super) closed: bool,
    // Minkowski sum with a disk, e.g. a circle or a rounded rectangle.
    pub(super) radius: Q,
    pub(super) arc: Option<Rc<arc::Arc>>,
    // Segment degrees index shared Bézier endpoints in points. Empty for lines.
    pub(super) degrees: Vec<usize>,
    // Compound paths preserve their winding, independently of group unions.
    pub(super) compound: usize,
    pub(super) evidence: CoverageEvidence,
    support: OnceCell<Option<support::Hull>>,
}

// An enclosure can exclude a collision without proving contact. Retain
// the independent witnesses that survive paint and coordinate transforms.
#[derive(Clone, Debug)]
pub(super) struct CoverageEvidence {
    pub(super) outer: bool,
    boundary: bool,
    uncertain_paint: bool,
    witness: Witness,
    // Inner edge of a mitered rectangle stroke, in unit-box coordinates.
    stroke_inset: Option<Box<XY>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Witness {
    None,
    FilledPath,
    // The hull of the transformed edge midpoints lies inside the ellipse.
    FilledEllipse,
    RoundStroke,
}

fn cross(a: &XY, b: &XY, p: &XY) -> Q {
    (&b[0] - &a[0]) * (&p[1] - &a[1]) - (&b[1] - &a[1]) * (&p[0] - &a[0])
}
fn squared(p: &XY, a: &XY, b: &XY) -> Q {
    let v = sub(b, a);
    let w = sub(p, a);
    let d = dot(&v, &v);
    let t = dot(&v, &w);
    if t <= Q::zero() {
        dot(&w, &w)
    } else if t >= d {
        let w = sub(p, b);
        dot(&w, &w)
    } else {
        dot(&w, &w) - t.pow(2) / d
    }
}
pub(super) fn edges(p: &[XY], closed: bool) -> impl Iterator<Item = (&XY, &XY)> {
    let count = if closed || p.len() == 1 {
        p.len()
    } else {
        p.len() - 1
    };
    p.iter().zip(p.iter().cycle().skip(1)).take(count)
}
fn inside(p: &XY, polygon: &[XY]) -> bool {
    let mut winding = 0;
    for (a, b) in edges(polygon, true) {
        if a[1] <= p[1] && b[1] > p[1] && cross(a, b, p).is_positive() {
            winding += 1
        }
        if b[1] <= p[1] && a[1] > p[1] && cross(a, b, p).is_negative() {
            winding -= 1
        }
    }
    winding != 0
}
fn polygon_distance(a: &[XY], ca: bool, b: &[XY], cb: bool) -> Q {
    if ca && inside(&b[0], a) || cb && inside(&a[0], b) {
        return Q::zero();
    }
    let mut best = None;
    for (p, q) in edges(a, ca) {
        for (r, s) in edges(b, cb) {
            let straddles =
                |p, q, r, s| cross(p, q, r).signum() * cross(p, q, s).signum() < Q::zero();
            if straddles(p, q, r, s) && straddles(r, s, p, q) {
                return Q::zero();
            }
            for d in [
                squared(p, r, s),
                squared(q, r, s),
                squared(r, p, q),
                squared(s, p, q),
            ] {
                if d.is_zero() {
                    return d;
                }
                if best.as_ref().is_none_or(|x| &d < x) {
                    best = Some(d)
                }
            }
        }
    }
    best.unwrap()
}
fn dist2(a: &Point, b: &Point) -> Check<Range> {
    let delta = |i: usize| a[i].sub(&b[i])?.square();
    delta(0)?.add(&delta(1)?)
}
fn exact(p: &Point) -> Check<XY> {
    Ok([p[0].singleton()?.clone(), p[1].singleton()?.clone()])
}

// Midpoint on the actual curve, never an off-curve control vertex.
fn midpoint(control: &[Point]) -> Check<Point> {
    let mut row = control.to_vec();
    let two = scalar(2);
    for n in (1..row.len()).rev() {
        for i in 0..n {
            for axis in 0..2 {
                row[i][axis] = row[i][axis].add(&row[i + 1][axis])?.div(&two)?;
            }
        }
    }
    Ok(row.swap_remove(0))
}

impl Part {
    // All projections use the same topology. The closing edge is implicit.
    fn segments<'a, T>(&'a self, values: &'a [T]) -> impl Iterator<Item = &'a [T]> {
        debug_assert_eq!(values.len(), self.points.len());
        let mut start = 0;
        let mut degrees = self.degrees.iter();
        std::iter::from_fn(move || {
            if start + 1 >= values.len() {
                return None;
            }
            let first = start;
            start += degrees.next().copied().unwrap_or(1);
            Some(&values[first..=start])
        })
    }

    pub(super) fn new(points: Vec<Point>, closed: bool) -> Self {
        Self {
            points,
            closed,
            radius: int(0),
            arc: None,
            degrees: vec![],
            compound: 1,
            evidence: CoverageEvidence {
                outer: false,
                boundary: true,
                uncertain_paint: false,
                witness: Witness::None,
                stroke_inset: None,
            },
            support: OnceCell::new(),
        }
    }
    fn point(p: Point) -> Self {
        Self::new(vec![p], false)
    }
    pub(super) fn hull(&self) -> Point {
        let mut b = self.points[0].clone();
        for p in &self.points[1..] {
            for (x, y) in b.iter_mut().zip(p) {
                include(x, &y.lo);
                include(x, &y.hi)
            }
        }
        b
    }
    pub(super) fn solid(&self) -> bool {
        self.closed && self.evidence.boundary && self.compound == 1 && self.radius.is_zero()
    }
    fn moving(&self) -> bool {
        self.points.iter().flatten().any(|r| r.lo != r.hi)
    }
    pub(super) fn fixed(&self) -> bool {
        !self.evidence.outer && !self.moving()
    }
    pub(super) fn vertices(&self) -> Check<Vec<XY>> {
        if self.evidence.outer {
            return Err("Need exact geometry beyond an outer bound".into());
        }
        self.points.iter().map(exact).collect()
    }
    fn distance(&self, b: &Self, fuel: &mut usize) -> Check<Range> {
        charge(fuel, 1 + self.points.len() + b.points.len())?;
        let radii = &self.radius + &b.radius;
        for (stroke, other) in [(self, b), (b, self)] {
            if let Some(arc) = &stroke.arc {
                if !other.evidence.outer && other.points.len() == 1 {
                    charge(fuel, 32)?;
                    return arc.distance(&stroke.points[0], &other.points[0], &radii);
                }
            }
        }
        let d = if self.points.len() == 1
            && b.points.len() == 1
            && !self.evidence.outer
            && !b.evidence.outer
        {
            dist2(&self.points[0], &b.points[0])?
        } else if self.fixed() && b.fixed() {
            if self.points.len().saturating_mul(b.points.len()) > 65536 {
                return Err("Region edge pair limit exceeded".into());
            }
            charge(
                fuel,
                self.points
                    .len()
                    .saturating_mul(b.points.len())
                    .saturating_mul(8),
            )?;
            Range::point(polygon_distance(
                &self.vertices()?,
                self.closed,
                &b.vertices()?,
                b.closed,
            ))
        } else {
            // Every pair of points is in these boxes. The lower bound is
            // sufficient to prove separation, even for animated curves.
            if let Some(bound) = self.curve_distance(b, fuel)? {
                return Ok(bound);
            }
            dist2(&self.hull(), &b.hull())?
        }
        .sqrt()?;
        Ok(Range {
            lo: (d.lo - &radii).max(int(0)),
            hi: if self.evidence.outer || b.evidence.outer {
                d.hi + radii
            } else {
                (d.hi - radii).max(int(0))
            },
        })
    }

    // A moving quadrilateral is convex throughout a time slice if every
    // vertex lies strictly on the same side of each nonincident directed
    // edge. Bound each signed distance before admitting a moving subject.
    fn moving_container(&self, subject: &Self) -> Check<bool> {
        if !self.closed || self.points.len() != 4 || !self.radius.is_zero() {
            return Err("Expected a fixed or quadrilateral container".into());
        }
        let mut direction = 0;
        for (i, p) in self.points.iter().enumerate() {
            let q = &self.points[(i + 1) % 4];
            let dx = q[0].sub(&p[0])?;
            let dy = q[1].sub(&p[1])?;
            let side = |r: &Point| -> Check<Range> {
                let x = dx.mul(&r[1].sub(&p[1])?)?;
                let y = dy.mul(&r[0].sub(&p[0])?)?;
                x.sub(&y)
            };
            for j in [2, 3] {
                let d = side(&self.points[(i + j) % 4])?;
                let sign = if d.lo.is_positive() {
                    1
                } else if d.hi.is_negative() {
                    -1
                } else {
                    return Err("Bounds overlap".into());
                };
                if direction != 0 && sign != direction {
                    return Err("Bounds overlap".into());
                }
                direction = sign;
            }
            let margin = dist2(p, q)?
                .sqrt()?
                .mul(&Range::point(subject.radius.clone()))?;
            for r in &subject.points {
                let d = side(r)?.mul(&scalar(direction))?;
                if d.lo < margin.hi {
                    return Err("Bounds overlap".into());
                }
            }
        }
        Ok(true)
    }
    fn contains(&self, a: &Self, fuel: &mut usize) -> Check<bool> {
        charge(
            fuel,
            self.points
                .len()
                .saturating_mul(a.points.len())
                .saturating_mul(3),
        )?;
        if let Some(result) = self.box_contains(a, fuel)? {
            return Ok(result);
        }
        if self.solid()
            && a.points.len() == 1
            && a.radius.is_zero()
            && !a.evidence.outer
            && (!self.fixed() || !a.fixed())
        {
            return Ok(self.winding_number(&a.points[0], fuel)? != 0);
        }
        if self.evidence.outer && a.points.len() == 1 && a.radius.is_zero() && !a.evidence.outer {
            if let Some(inset) = &self.evidence.stroke_inset {
                if !self.moving() && !a.moving() && !self.evidence.uncertain_paint {
                    // Affine transforms preserve these two fractions, including
                    // under reflection. The open interior of the ring is empty.
                    let (o, x, y) = (
                        exact(&self.points[0])?,
                        exact(&self.points[1])?,
                        exact(&self.points[3])?,
                    );
                    let p = exact(&a.points[0])?;
                    let det = cross(&o, &x, &y);
                    if !det.is_zero() {
                        let uv = [cross(&o, &p, &y) / &det, cross(&o, &x, &p) / &det];
                        return Ok(uv.iter().all(|u| u >= &int(0) && u <= &int(1))
                            && uv
                                .iter()
                                .zip(inset.iter())
                                .any(|(u, s)| u <= s || u + s >= int(1)));
                    }
                }
            }
            let distance = self.distance(a, fuel)?;
            if distance.lo > int(0) {
                return Ok(false);
            }
            if (self.evidence.boundary || self.arc.is_some())
                && !self.radius.is_zero()
                && distance.hi.is_zero()
            {
                return Ok(true);
            }
            if self.evidence.witness == Witness::FilledEllipse {
                let mut inner = Vec::with_capacity(4);
                for (u, v) in self.points.iter().zip(self.points.iter().cycle().skip(1)) {
                    inner.push(std::array::from_fn(|i| Range {
                        lo: (&u[i].lo + &v[i].lo) / int(2),
                        hi: (&u[i].hi + &v[i].hi) / int(2),
                    }));
                }
                if Part::new(inner, true).winding_number(&a.points[0], fuel)? != 0 {
                    return Ok(true);
                }
            }
            if self.evidence.witness == Witness::RoundStroke && self.evidence.boundary {
                // Query the entire pen-expanded box. A defined winding
                // certifies separation from the contour, inside or outside.
                let expanded = a.points[0].each_ref().map(|axis| Range {
                    lo: &axis.lo - &self.radius,
                    hi: &axis.hi + &self.radius,
                });
                self.winding_number(&expanded, fuel)?;
                return Ok(false);
            }
            if self.evidence.witness == Witness::FilledPath {
                if self.winding_number(&a.points[0], fuel)? != 0 {
                    return Ok(true);
                }
                // Include the pen in the query. A zero winding over this
                // entire box also excludes contact with the stroked curve.
                let expanded = a.points[0].each_ref().map(|axis| Range {
                    lo: &axis.lo - &self.radius,
                    hi: &axis.hi + &self.radius,
                });
                if self.winding_number(&expanded, fuel)? == 0 {
                    return Ok(false);
                }
            }
        }
        if self.solid() && !self.degrees.is_empty() {
            return self.contour_contains(a, fuel);
        }
        if self.evidence.outer {
            return Err("Containment needs an exact target region".into());
        }
        let margin = &self.radius - &a.radius;
        if self.points.len() == 1 {
            if margin.is_negative() && a.evidence.outer {
                return Err("Need exact geometry beyond an outer bound".into());
            }
            if margin.is_negative() {
                return Ok(false);
            }
            let r2 = Range::point(margin.pow(2));
            for p in &a.points {
                if !dist2(p, &self.points[0])?.compare("≤", &r2)? {
                    return if a.evidence.outer {
                        Err("Need tighter curve bounds".into())
                    } else {
                        Ok(false)
                    };
                }
            }
            return Ok(true);
        }
        if !self.fixed() {
            return self.moving_container(a);
        }
        let b = self.vertices()?;
        if a.points.len() == 1 && a.fixed() && !margin.is_negative() {
            let p = exact(&a.points[0])?;
            return Ok(polygon_distance(&[p], false, &b, self.closed) <= margin.pow(2));
        }
        // A convex polygon is the intersection of its oriented supporting
        // half-planes. Erode by the subject radius before checking its vertices.
        let mut sign = Q::zero();
        if !self.closed || self.radius > Q::zero() {
            return Err("Expected a convex polygonal container".into());
        }
        if b.len() > 256 {
            return Err("Convex container edge limit exceeded".into());
        }
        charge(fuel, b.len().saturating_mul(b.len()))?;
        for (p, q) in edges(&b, true) {
            for r in &b {
                let s = cross(p, q, r).signum();
                if s.is_zero() {
                    continue;
                }
                if sign.is_zero() {
                    sign = s
                } else if s != sign {
                    return Err("Nonconvex container".into());
                }
            }
        }
        if sign.is_zero() {
            return Err("Degenerate container".into());
        }
        for (p, q) in edges(&b, true) {
            let v = sub(q, p);
            let threshold = Range::point(dot(&v, &v) * a.radius.pow(2)).sqrt()?;
            for r in &a.points {
                let offset = |i: usize| r[i].sub(&Range::point(p[i].clone()));
                let x = Range::point(&sign * &v[0]).mul(&offset(1)?)?;
                let y = Range::point(&sign * &v[1]).mul(&offset(0)?)?;
                if !x.sub(&y)?.compare("≥", &threshold)? {
                    return if a.evidence.outer {
                        Err("Need tighter curve bounds".into())
                    } else {
                        Ok(false)
                    };
                }
            }
        }
        Ok(true)
    }
}

#[derive(Clone, Debug)]
pub(super) struct Region(pub(super) Rc<Expr>);
#[derive(Debug)]
pub(super) enum Expr {
    Parts(Vec<Part>),
    Union(Region, Region),
    Inter(Region, Region),
    Diff(Region, Region),
    Complement(Region),
}
