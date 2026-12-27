use super::*;
use std::collections::BTreeSet;
use Expr::*;

// One representative coordinate and the extent of its cell on each axis.
type Grid = [Vec<(Q, Option<Q>)>; 2];

// Membership in a union needs just one positive witness. An inconclusive
// sibling cannot invalidate it. Budget and arithmetic failures still escape.
fn any_member(results: impl Iterator<Item = Check<bool>>) -> Check<bool> {
    let mut unresolved = None;
    for result in results {
        match result {
            Ok(true) => return Ok(true),
            Ok(false) => (),
            Err(e)
                if matches!(
                    e.as_str(),
                    "Bounds overlap" | "Containment needs an exact target region"
                ) =>
            {
                if unresolved.is_none() || e == "Bounds overlap" {
                    unresolved = Some(e);
                }
            }
            Err(e) => return Err(e),
        }
    }
    unresolved.map_or(Ok(false), Err)
}

impl Region {
    pub(in crate::verify) fn empty() -> Self {
        Self(Rc::new(Parts(vec![])))
    }
    pub(in crate::verify) fn point(x: Range, y: Range) -> Self {
        Self(Rc::new(Parts(vec![Part::point([x, y])])))
    }
    pub(in crate::verify) fn combine(&self, op: &str, b: &Self) -> Self {
        let a = self.clone();
        let b = b.clone();
        Self(Rc::new(match op {
            "∩" => Inter(a, b),
            "∪" => Union(a, b),
            "∖" => Diff(a, b),
            "ᶜ" => Complement(a),
            _ => unreachable!(),
        }))
    }
    pub(in crate::verify) fn parts(&self) -> Check<Vec<&Part>> {
        match self.0.as_ref() {
            Parts(v) => Ok(v.iter().collect()),
            Union(a, b) => {
                let mut v = a.parts()?;
                v.extend(b.parts()?);
                Ok(v)
            }
            _ => Err("Expected a union of geometric objects".into()),
        }
    }
    pub(in crate::verify) fn summary(&self) -> serde_json::Value {
        let Ok(parts) = self.parts() else {
            return serde_json::json!({"region":"set expression"});
        };
        let bounds = Self::bounds(&parts);
        serde_json::json!({"parts":parts.len(),"bounds":bounds.map(|[x,y]|[show(&x.lo),show(&y.lo),show(&x.hi),show(&y.hi)])})
    }
    pub(super) fn bounds(parts: &[&Part]) -> Option<Point> {
        let mut bounds: Option<Point> = None;
        for p in parts {
            let mut box_ = p.hull();
            for axis in &mut box_ {
                axis.lo -= &p.radius;
                axis.hi += &p.radius;
            }
            let current = bounds.get_or_insert_with(|| box_.clone());
            for (axis, r) in current.iter_mut().zip(box_) {
                include(axis, &r.lo);
                include(axis, &r.hi)
            }
        }
        bounds
    }
    // Only called after proving containment in the rectangular viewport.
    // The control hull includes strokes and may extend past the proved
    // boundary, so a negative hull margin contributes the known floor zero.
    pub(in crate::verify) fn viewport_margins(&self, viewport: &Self) -> Option<[Q; 4]> {
        let [x, y] = Self::bounds(&self.parts().ok()?)?;
        let [u, v] = Self::bounds(&viewport.parts().ok()?)?;
        Some([x.lo - u.lo, y.lo - v.lo, u.hi - x.hi, v.hi - y.hi].map(|q| q.max(int(0))))
    }
    pub(in crate::verify) fn separated(&self, other: &Self, fuel: &mut usize) -> Check<bool> {
        Ok(match (self.outer_box(fuel)?, other.outer_box(fuel)?) {
            (Some(x), Some(y)) => (0..2).any(|i| x[i].hi < y[i].lo || x[i].lo > y[i].hi),
            _ => false,
        })
    }
    pub(in crate::verify) fn distance(&self, b: &Self, fuel: &mut usize) -> Check<Range> {
        let mut lower: Option<Q> = None;
        let mut upper: Option<Q> = None;
        let (Ok(left), Ok(right)) = (self.parts(), b.parts()) else {
            return self.cell_distance(b, fuel);
        };
        for ps in [&left, &right] {
            if !ps.is_empty() && ps.iter().all(|p| p.evidence.uncertain_paint) {
                if ps.iter().any(|p| p.moving()) {
                    return Err("Bounds overlap".into());
                }
                return Err("Distance requires a nonempty painted region".into());
            }
        }
        if left.len().saturating_mul(right.len()) > 65536 {
            return Err("Region pair limit exceeded".into());
        }
        for x in left {
            for y in &right {
                let d = x.distance(y, fuel)?;
                lower = Some(match lower {
                    Some(v) => v.min(d.lo),
                    None => d.lo,
                });
                if !x.evidence.uncertain_paint && !y.evidence.uncertain_paint {
                    upper = Some(match upper {
                        Some(v) => v.min(d.hi),
                        None => d.hi,
                    });
                }
            }
        }
        match (lower, upper) {
            (Some(lo), Some(hi)) => Ok(Range { lo, hi }),
            _ => Err("Distance requires nonempty regions".into()),
        }
    }
    // Infima are unchanged by closing each occupied face independently.
    // Include zero-width faces: two disjoint visible sets can have zero gap.
    fn boxes(&self, fuel: &mut usize) -> Check<Vec<Point>> {
        let mut cuts = std::array::from_fn(|_| BTreeSet::new());
        self.cuts(&mut cuts, fuel)?;
        let [xs, ys] = Self::grid(cuts, false, fuel)?;
        let mut boxes = vec![];
        for (x, w) in &xs {
            for (y, h) in &ys {
                if self.has([Range::point(x.clone()), Range::point(y.clone())], fuel)? {
                    let extent = |c: &Q, w: &Option<Q>| -> Check<Range> {
                        let r = w.as_ref().ok_or("Unbounded region distance")? / int(2);
                        Ok(Range {
                            lo: c - &r,
                            hi: c + r,
                        })
                    };
                    boxes.push([extent(x, w)?, extent(y, h)?]);
                }
            }
        }
        Ok(boxes)
    }
    fn cell_distance(&self, b: &Self, fuel: &mut usize) -> Check<Range> {
        let x = self.boxes(fuel)?;
        let y = b.boxes(fuel)?;
        let pairs = x.len().saturating_mul(y.len());
        if pairs > 65536 {
            return Err("Region pair limit exceeded".into());
        }
        charge(fuel, pairs * 4)?;
        let mut best: Option<Q> = None;
        for a in &x {
            for b in &y {
                let gap = |i: usize| (&a[i].lo - &b[i].hi).max(&b[i].lo - &a[i].hi).max(int(0));
                let d = gap(0).pow(2) + gap(1).pow(2);
                best = Some(best.map_or(d.clone(), |v| v.min(d)));
            }
        }
        Range::point(best.ok_or("Distance requires nonempty regions")?).sqrt()
    }
    pub(super) fn member(&self, p: &Part, fuel: &mut usize) -> Check<bool> {
        match self.0.as_ref() {
            Inter(a, b) => Ok(a.member(p, fuel)? && b.member(p, fuel)?),
            Union(a, b) => any_member([a, b].into_iter().map(|r| r.member(p, fuel))),
            Diff(a, b) => Ok(a.member(p, fuel)? && !b.member(p, fuel)?),
            Complement(a) => Ok(!a.member(p, fuel)?),
            Parts(v) => {
                let mut rest = v.as_slice();
                any_member(std::iter::from_fn(|| {
                    let x = rest.first()?;
                    if x.compound == 0 || x.compound > rest.len() {
                        return Some(Err("Incomplete compound path".into()));
                    }
                    let (compound, tail) = rest.split_at(x.compound);
                    rest = tail;
                    Some(
                        if x.compound > 1
                            && compound.iter().all(|c| c.closed && c.evidence.boundary)
                        {
                            compound
                                .iter()
                                .try_fold(0i64, |sum, c| {
                                    c.winding_number(&p.points[0], fuel)
                                        .map(|n| sum + i64::from(n))
                                })
                                .map(|s| s != 0)
                        } else {
                            any_member(compound.iter().map(|c| c.contains(p, fuel)))
                        },
                    )
                }))
            }
        }
    }
    pub(in crate::verify) fn has(&self, p: Point, fuel: &mut usize) -> Check<bool> {
        self.member(&Part::point(p), fuel)
    }

    fn vacant(&self, fuel: &mut usize) -> Check<bool> {
        match self.0.as_ref() {
            Parts(v) if !v.is_empty() && v.iter().all(|p| p.evidence.uncertain_paint) => {
                if v.iter().any(Part::moving) {
                    return Err("Bounds overlap".into());
                }
                Err("Cannot establish nonempty paint".into())
            }
            Parts(v) => Ok(v.is_empty()),
            Union(a, b) => Ok(a.vacant(fuel)? && b.vacant(fuel)?),

            Inter(a, b) if matches!(b.0.as_ref(), Complement(_)) => {
                let Complement(v) = b.0.as_ref() else {
                    unreachable!()
                };
                a.subset(v, fuel)
            }
            Inter(a, b) if a.parts().is_ok() && b.parts().is_ok() => {
                if a.vacant(fuel)? || b.vacant(fuel)? {
                    return Ok(true);
                }
                match a.distance(b, fuel)?.compare(">", &scalar(0)) {
                    Err(e)
                        if e == "Bounds overlap"
                            && (a.has_stroke_trace() || b.has_stroke_trace())
                            && self.occupied(fuel)? =>
                    {
                        Ok(false)
                    }
                    verdict => verdict,
                }
            }
            Diff(_, _) | Inter(_, _) if self.uncertain_edges() && self.occupied(fuel)? => Ok(false),
            Diff(a, b) => a.subset(b, fuel),
            _ if self.uncertain_edges() => Err("Bounds overlap".into()),
            _ => Ok(self.cells(false, fuel)?.is_none()),
        }
    }
    fn subset(&self, b: &Self, fuel: &mut usize) -> Check<bool> {
        match (self.0.as_ref(), b.0.as_ref()) {
            (Parts(v), _) if v.is_empty() => Ok(true),
            (_, Parts(v)) if v.is_empty() => self.vacant(fuel),
            (Union(a, c), _) => Ok(a.subset(b, fuel)? && c.subset(b, fuel)?),
            (_, Inter(c, d)) => Ok(self.subset(c, fuel)? && self.subset(d, fuel)?),
            (_, Complement(c)) => self.combine("∩", c).vacant(fuel),
            (Parts(v), Parts(w)) if w.len() == 1 => {
                let mut unresolved = None;
                for p in v {
                    match w[0].contains(p, fuel) {
                        Ok(false) => return Ok(false),
                        Ok(true) => (),
                        Err(e) if e == "Bounds overlap" => unresolved = Some(e),
                        Err(e) => return Err(e),
                    }
                }
                unresolved.map_or(Ok(true), Err)
            }
            (Diff(a, _), _) if a.subset(b, fuel) == Ok(true) => Ok(true),
            (Inter(a, c), _) if a.subset(b, fuel) == Ok(true) || c.subset(b, fuel) == Ok(true) => {
                Ok(true)
            }
            _ if self.uncertain_edges() || b.uncertain_edges() => {
                if self.combine("∖", b).occupied(fuel)? {
                    Ok(false)
                } else {
                    Err("Bounds overlap".into())
                }
            }
            _ => Ok(self.combine("∖", b).cells(false, fuel)?.is_none()),
        }
    }
    pub(in crate::verify) fn compare(&self, op: &str, b: &Self, fuel: &mut usize) -> Check<bool> {
        match op {
            "⊆" => self.subset(b, fuel),
            "⊇" => b.subset(self, fuel),
            "⊂" => Ok(self.subset(b, fuel)? && !b.subset(self, fuel)?),
            "⊃" => b.compare("⊂", self, fuel),
            "=" | "==" => Ok(self.subset(b, fuel)? && b.subset(self, fuel)?),
            "≠" | "!=" => Ok(!self.compare("=", b, fuel)?),
            _ => Err("Expected a set comparison".into()),
        }
    }
    // A rectilinear arrangement has constant membership in each open cell,
    // on each open edge and at each vertex. Include the two unbounded rays
    // on each axis for planar complements. Never infer emptiness from area.
    pub(in crate::verify) fn cuts(
        &self,
        cuts: &mut [BTreeSet<Q>; 2],
        fuel: &mut usize,
    ) -> Check<()> {
        match self.0.as_ref() {
            Parts(v) => {
                for p in v {
                    charge(fuel, p.points.len())?;
                    if !p.radius.is_zero() {
                        return Err("Expected straight region edges".into());
                    }
                    if !p.fixed() {
                        return Err(if p.evidence.outer {
                            "Expected fixed rectilinear regions"
                        } else {
                            "Bounds overlap"
                        }
                        .into());
                    }
                    let pts = p.vertices()?;
                    for (a, b) in edges(&pts, p.closed) {
                        if a[0] != b[0] && a[1] != b[1] {
                            return Err("Expected axis-aligned edges".into());
                        }
                    }
                    for [x, y] in pts {
                        cuts[0].insert(x);
                        cuts[1].insert(y);
                    }
                }
            }
            Complement(a) => a.cuts(cuts, fuel)?,
            Inter(a, b) | Union(a, b) | Diff(a, b) => {
                a.cuts(cuts, fuel)?;
                b.cuts(cuts, fuel)?
            }
        }
        Ok(())
    }
    pub(in crate::verify) fn grid(
        cuts: [BTreeSet<Q>; 2],
        measure: bool,
        fuel: &mut usize,
    ) -> Check<Grid> {
        let [xs, ys] = cuts.map(|c| {
            let mut result = vec![];
            let mut prev: Option<Q> = None;
            for v in c {
                if let Some(a) = prev {
                    result.push(((&a + &v) / int(2), Some(&v - a)))
                } else {
                    result.push((&v - int(1), None))
                }
                if !measure {
                    result.push((v.clone(), Some(int(0))))
                }
                prev = Some(v);
            }
            result.push((prev.unwrap_or_default() + int(1), None));
            result
        });
        if xs.len().saturating_mul(ys.len()) > 16384 {
            return Err("Region cell limit exceeded".into());
        }
        charge(fuel, xs.len().saturating_mul(ys.len()))?;
        Ok([xs, ys])
    }
    fn cells(&self, measure: bool, fuel: &mut usize) -> Check<Option<Q>> {
        let mut cuts = std::array::from_fn(|_| BTreeSet::new());
        self.cuts(&mut cuts, fuel)?;
        let [xs, ys] = Self::grid(cuts, measure, fuel)?;
        let mut area = Q::zero();
        for (x, w) in xs {
            for (y, h) in &ys {
                if self.has([Range::point(x.clone()), Range::point(y.clone())], fuel)? {
                    if !measure {
                        return Ok(Some(int(0)));
                    }
                    area +=
                        w.as_ref().ok_or("Infinite area")? * h.as_ref().ok_or("Infinite area")?;
                }
            }
        }
        Ok(measure.then_some(area))
    }
    pub(in crate::verify) fn area(&self, fuel: &mut usize) -> Check<Range> {
        if let Parts(parts) = self.0.as_ref() {
            if let [p] = parts.as_slice() {
                if !p.evidence.outer && p.points.len() == 1 {
                    return trajectory::pi().op("*", &Range::point(p.radius.pow(2)));
                }
                if !p.closed && p.radius.is_zero() && !p.evidence.outer {
                    return Ok(scalar(0));
                }
            }
        }
        Ok(Range::point(self.cells(true, fuel)?.unwrap()))
    }
}
