//! Conservative set evaluation. A box is a possible location, never evidence
//! of contact. For nonemptiness, carry an actual moving contour point through
//! the expression, bounding membership both from inside and from outside.
use super::*;
use Expr::*;

#[derive(Clone, Copy)]
struct Membership {
    inside: bool,
    possible: bool,
}
impl Membership {
    fn known(v: bool) -> Self {
        Self {
            inside: v,
            possible: v,
        }
    }
    fn negate(self) -> Self {
        Self {
            inside: !self.possible,
            possible: !self.inside,
        }
    }
    fn intersect(self, b: Self) -> Self {
        Self {
            inside: self.inside && b.inside,
            possible: self.possible && b.possible,
        }
    }
}

impl Region {
    pub(super) fn outer_box(&self, fuel: &mut usize) -> Check<Option<Point>> {
        charge(fuel, 1)?;
        match self.0.as_ref() {
            Parts(v) => {
                charge(fuel, v.iter().map(|p| p.points.len()).sum())?;
                Ok(Self::bounds(&v.iter().collect::<Vec<_>>()))
            }
            Diff(a, _) => a.outer_box(fuel),
            Complement(_) => Ok(None),
            Union(a, b) | Inter(a, b) => {
                let (u, v) = (a.outer_box(fuel)?, b.outer_box(fuel)?);
                if matches!(&*self.0, Union(..)) {
                    Ok(u.zip(v).map(|(x, y)| {
                        std::array::from_fn(|i| Range {
                            lo: x[i].lo.clone().min(y[i].lo.clone()),
                            hi: x[i].hi.clone().max(y[i].hi.clone()),
                        })
                    }))
                } else {
                    Ok(match (u, v) {
                        (Some(mut x), Some(y)) => {
                            for (r, s) in x.iter_mut().zip(y) {
                                if s.lo > r.hi || r.lo > s.hi {
                                    return Ok(None);
                                }
                                if s.lo > r.lo {
                                    r.lo = s.lo
                                }
                                if s.hi < r.hi {
                                    r.hi = s.hi
                                }
                            }
                            Some(x)
                        }
                        (u, v) => u.or(v),
                    })
                }
            }
        }
    }
    fn membership(&self, source: &Part, pt: &Part, fuel: &mut usize) -> Check<Membership> {
        charge(fuel, 1)?;
        Ok(match &*self.0 {
            Parts(v) if v.iter().any(|p| std::ptr::eq(p, source)) => Membership::known(true),
            Parts(_) => match self.member(pt, fuel) {
                Ok(v) => Membership::known(v),
                Err(e)
                    if matches!(
                        e.as_str(),
                        "Bounds overlap"
                            | "Containment needs an exact target region"
                            | "Need exact geometry beyond an outer bound"
                            | "Need tighter curve bounds"
                            | "Expected a convex polygonal container"
                            | "Expected a fixed or quadrilateral container"
                    ) =>
                {
                    Membership {
                        inside: false,
                        possible: true,
                    }
                }
                Err(e) => return Err(e),
            },
            Complement(a) => a.membership(source, pt, fuel)?.negate(),
            Inter(a, b) => a
                .membership(source, pt, fuel)?
                .intersect(b.membership(source, pt, fuel)?),
            Diff(a, b) => a
                .membership(source, pt, fuel)?
                .intersect(b.membership(source, pt, fuel)?.negate()),
            Union(a, b) => a
                .membership(source, pt, fuel)?
                .negate()
                .intersect(b.membership(source, pt, fuel)?.negate())
                .negate(),
        })
    }

    // A witness can vary with t. Its enclosing box must meet each other
    // condition for the entire time slice, including the opaque covers.
    pub(super) fn occupied(&self, fuel: &mut usize) -> Check<bool> {
        let mut stack = vec![self];
        let mut work = 0;
        while let Some(r) = stack.pop() {
            charge(fuel, 1)?;
            match &*r.0 {
                Union(a, b) | Inter(a, b) => stack.extend([b, a]),
                Diff(a, _) => stack.push(a),
                Complement(_) => (),
                Parts(v) => {
                    for p in v {
                        if !p.boundary || p.uncertain_paint || p.compound != 1 || p.arc.is_some() {
                            continue;
                        }
                        let mut test = |point: Point| -> Check<bool> {
                            work += 1;
                            Ok(self.membership(p, &Part::point(point), fuel)?.inside)
                        };
                        let mut j = 0;
                        // First try the midpoint of each real segment, never a
                        // control vertex off the curve.
                        for k in 0..p.points.len() - 1 {
                            let d = p.degrees.get(k).copied().unwrap_or(1);
                            let mut row = p.points[j..=j + d].to_vec();
                            for n in (1..=d).rev() {
                                for i in 0..n {
                                    for axis in 0..2 {
                                        row[i][axis] = row[i][axis]
                                            .op("+", &row[i + 1][axis])?
                                            .op("/", &scalar(2))?;
                                    }
                                }
                            }
                            if test(row.remove(0))? {
                                return Ok(true);
                            }
                            j += d;
                            if j + 1 == p.points.len() || k >= 7 {
                                break;
                            }
                        }
                        if test(p.points[0].clone())? {
                            return Ok(true);
                        }
                        if work >= 24 {
                            return Ok(false);
                        }
                    }
                }
            }
        }
        Ok(false)
    }
    pub(super) fn has_stroke_trace(&self) -> bool {
        match &*self.0 {
            Parts(v) => v.iter().any(|p| p.stroke_only),
            Union(a, b) => a.has_stroke_trace() || b.has_stroke_trace(),
            _ => false,
        }
    }
    pub(super) fn uncertain_edges(&self) -> bool {
        match &*self.0 {
            Parts(v) => v.iter().any(|p| !p.fixed() || !p.radius.is_zero()),
            Inter(a, b) | Diff(a, b) | Union(a, b) => a.uncertain_edges() || b.uncertain_edges(),
            Complement(a) => a.uncertain_edges(),
        }
    }
}
