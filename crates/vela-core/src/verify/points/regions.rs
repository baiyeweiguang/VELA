//! Closed geometric regions in root user units. Only use enclosures in
//! directions where they imply the claim. An overlapping enclosure is not a
//! collision witness. Boolean combinations retain boundaries (including holes).
use super::*;
use crate::verify::artifact::{dot, sub, Point as XY};
use num_traits::Signed;
use std::rc::Rc;

mod arc;
mod contours;
mod decode;
mod support;
pub(super) use contours::Contours;
mod bounds;
mod sets;

#[derive(Clone, Debug)]
struct Part {
    points: Vec<Point>,
    closed: bool,
    // Minkowski sum with a disk, e.g. a circle or a rounded rectangle.
    radius: Q,
    arc: Option<Rc<arc::Arc>>,
    // A Bézier control hull or other outer enclosure, not exact geometry.
    outer: bool,
    // Segment degrees index shared Bézier endpoints in points. Empty for lines.
    degrees: Vec<usize>,
    // A point of the original contour gives an upper bound only if it is
    // actually present (an outer paint/ellipse box does not imply contact).
    boundary: bool,
    // Compound paths preserve their winding, independently of group unions.
    compound: usize,
    uncertain_paint: bool,
    // A filled contour still certifies its interior when its stroke is only
    // bounded. Never infer opacity outside that contour from a pen bound.
    filled_path: bool,
    stroke_only: bool,
    // Inner edge of a mitered rectangle stroke, in unit-box coordinates.
    stroke_inset: Option<Box<XY>>,
    // For an ellipse the transformed box edge midpoints are on the
    // original ellipse. Their convex hull stays inside a full fill.
    filled_ellipse: bool,
    support: OnceCell<Option<support::Hull>>,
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
fn edges(p: &[XY], closed: bool) -> impl Iterator<Item = (&XY, &XY)> {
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
    let delta = |i: usize| a[i].op("-", &b[i])?.op("^", &scalar(2));
    delta(0)?.op("+", &delta(1)?)
}
fn exact(p: &Point) -> Check<XY> {
    Ok([p[0].singleton()?.clone(), p[1].singleton()?.clone()])
}

impl Part {
    fn new(points: Vec<Point>, closed: bool) -> Self {
        Self {
            points,
            closed,
            radius: int(0),
            arc: None,
            outer: false,
            degrees: vec![],
            boundary: true,
            compound: 1,
            uncertain_paint: false,
            filled_path: false,
            stroke_only: false,
            stroke_inset: None,
            filled_ellipse: false,
            support: OnceCell::new(),
        }
    }
    fn point(p: Point) -> Self {
        Self::new(vec![p], false)
    }
    fn hull(&self) -> Point {
        let mut b = self.points[0].clone();
        for p in &self.points[1..] {
            for (x, y) in b.iter_mut().zip(p) {
                include(x, &y.lo);
                include(x, &y.hi)
            }
        }
        b
    }
    fn solid(&self) -> bool {
        self.closed && self.boundary && self.compound == 1 && self.radius.is_zero()
    }
    fn moving(&self) -> bool {
        self.points.iter().flatten().any(|r| r.lo != r.hi)
    }
    fn fixed(&self) -> bool {
        !self.outer && !self.moving()
    }
    fn vertices(&self) -> Check<Vec<XY>> {
        if self.outer {
            return Err("Need exact geometry beyond an outer bound".into());
        }
        self.points.iter().map(exact).collect()
    }
    fn distance(&self, b: &Self, fuel: &mut usize) -> Check<Range> {
        charge(fuel, 1 + self.points.len() + b.points.len())?;
        let radii = &self.radius + &b.radius;
        for (stroke, other) in [(self, b), (b, self)] {
            if let Some(arc) = &stroke.arc {
                if !other.outer && other.points.len() == 1 {
                    charge(fuel, 32)?;
                    return arc.distance(&stroke.points[0], &other.points[0], &radii);
                }
            }
        }
        let d = if self.points.len() == 1 && b.points.len() == 1 && !self.outer && !b.outer {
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
            hi: if self.outer || b.outer {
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
            let dx = q[0].op("-", &p[0])?;
            let dy = q[1].op("-", &p[1])?;
            let side = |r: &Point| -> Check<Range> {
                let x = dx.op("*", &r[1].op("-", &p[1])?)?;
                let y = dy.op("*", &r[0].op("-", &p[0])?)?;
                x.op("-", &y)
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
                .op("*", &Range::point(subject.radius.clone()))?;
            for r in &subject.points {
                let d = side(r)?.op("*", &scalar(direction))?;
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
            && !a.outer
            && (!self.fixed() || !a.fixed())
        {
            return Ok(self.winding_number(&a.points[0], fuel)? != 0);
        }
        if self.outer && a.points.len() == 1 && a.radius.is_zero() && !a.outer {
            if let Some(inset) = &self.stroke_inset {
                if !self.moving() && !a.moving() && !self.uncertain_paint {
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
            if (self.boundary || self.arc.is_some())
                && !self.radius.is_zero()
                && distance.hi.is_zero()
            {
                return Ok(true);
            }
            if self.filled_ellipse {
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
            if self.stroke_only && self.boundary {
                // Query the entire pen-expanded box. A defined winding
                // certifies separation from the contour, inside or outside.
                let expanded = a.points[0].each_ref().map(|axis| Range {
                    lo: &axis.lo - &self.radius,
                    hi: &axis.hi + &self.radius,
                });
                self.winding_number(&expanded, fuel)?;
                return Ok(false);
            }
            if self.filled_path {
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
        if self.outer {
            return Err("Containment needs an exact target region".into());
        }
        let margin = &self.radius - &a.radius;
        if self.points.len() == 1 {
            if margin.is_negative() && a.outer {
                return Err("Need exact geometry beyond an outer bound".into());
            }
            if margin.is_negative() {
                return Ok(false);
            }
            let r2 = Range::point(margin.pow(2));
            for p in &a.points {
                if !dist2(p, &self.points[0])?.compare("≤", &r2)? {
                    return if a.outer {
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
                let offset = |i: usize| r[i].op("-", &Range::point(p[i].clone()));
                let x = Range::point(&sign * &v[0]).op("*", &offset(1)?)?;
                let y = Range::point(&sign * &v[1]).op("*", &offset(0)?)?;
                if !x.op("-", &y)?.compare("≥", &threshold)? {
                    return if a.outer {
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
pub(in crate::verify) struct Region(Rc<Expr>);
#[derive(Debug)]
enum Expr {
    Parts(Vec<Part>),
    Union(Region, Region),
    Inter(Region, Region),
    Diff(Region, Region),
    Complement(Region),
}
