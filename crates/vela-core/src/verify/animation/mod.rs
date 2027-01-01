//! Clocks, keyframe tracks and certified interpolation of SVG animation.
use super::{number::*, svg::*, trajectory, Check};
use crate::Node;
use num_traits::{One, Zero};
mod clock;
mod events;
pub(super) mod keyframes;
pub(super) mod motion;
mod sample;
pub(super) mod spline;
pub(super) use clock::{Clock, Phase};
pub(super) use sample::{sample, Sample};
pub(super) use spline::Spline;
pub(super) struct Instant(pub Q, pub bool);
#[derive(PartialEq)]
pub(super) struct Track {
    pub(super) kind: Kind,
    pub(super) keys: Vec<(Q, Vec<Q>)>,
    pub(super) clock: Option<Clock>,
    pub(super) before: Vec<Q>,
    pub(super) splines: Vec<Spline>,
}
impl Track {
    // Only the decoded verifier representation is canonicalized. Preserve the
    // winding of each segment by subtracting one offset from the entire track.
    pub(super) fn new(
        kind: Kind,
        mut rows: Vec<(Q, Vec<Q>)>,
        mut clock: Option<Clock>,
        splines: Vec<Spline>,
    ) -> Self {
        // A delayed track carries its underlying row separately. It must
        // never participate in key interpolation or angular normalization.
        let before = if clock.as_ref().is_some_and(|c| c.begin > Q::zero()) {
            rows.remove(0).1
        } else {
            vec![]
        };
        if kind == Kind::Rotate {
            let offset = (&rows[0].1[0] / int(360)).floor() * int(360);
            for (_, v) in &mut rows {
                v[0] -= &offset;
            }
        }
        // Equal chord slopes do not imply equal motion under easing.
        if !splines.is_empty() {
            return Self {
                kind,
                keys: rows,
                clock,
                before,
                splines,
            };
        }
        let mut keys: Vec<(Q, Vec<Q>)> = Vec::with_capacity(rows.len());
        for (t, v) in rows {
            while let [.., (a, x), (b, y)] = keys.as_slice() {
                // The slopes must agree for every component, including pivots.
                if !x
                    .iter()
                    .zip(y)
                    .zip(&v)
                    .all(|((i, j), k)| (j - i) * (&t - b) == (k - j) * (b - a))
                {
                    break;
                }
                keys.pop();
            }
            keys.push((t, v));
        }
        if before.is_empty() && keys.len() == 2 && keys[0].1 == keys[1].1 {
            keys.pop();
            clock = None;
        }
        Self {
            kind,
            keys,
            clock,
            before,
            splines,
        }
    }

    pub(super) fn animated(a: &Node, clock: Clock) -> Check<Self> {
        if !keyframes::allowed(a, &["type", "additive"])
            || get(a, "attributeName") != "transform"
            || a.attrs
                .get("additive")
                .is_some_and(|v| !matches!(v.as_str(), "replace" | "sum"))
            || !a.children.is_empty()
        {
            return Err("Unsupported animateTransform attributes".into());
        }
        let kind = Kind::parse(get(a, "type"))?;
        if kind == Kind::Matrix {
            return Err("Unsupported animateTransform type".into());
        }
        let rows = keyframes::values(a)?;
        let (times, splines) = keyframes::grid(a, rows.len())?;
        let mut keys: Vec<_> = times
            .into_iter()
            .zip(rows)
            .map(|(t, v)| Ok((t, kind.args(v)?)))
            .collect::<Check<_>>()?;
        if clock.begin > Q::zero() {
            keys.insert(0, (Q::zero(), kind.identity()));
        }
        Ok(Self::new(kind, keys, Some(clock), splines))
    }

    // At phase 1 return the left limit. A reset to phase 0 is a separate point.
    pub(super) fn linear_row(&self, u: &Q) -> Vec<Q> {
        debug_assert!(self.splines.is_empty());
        let i = self.keys.partition_point(|(t, _)| t <= u) - 1;
        let (t0, v0) = &self.keys[i];
        if self.clock.is_none() || u == t0 {
            return v0.clone();
        }
        let (t1, v1) = &self.keys[i + 1];
        let f = (u - t0) / (t1 - t0);
        v0.iter().zip(v1).map(|(x, y)| x + (y - x) * &f).collect()
    }

    // The two bounds are ordered by progress, not per coordinate. A negative
    // component may decrease. This keeps both ends on the same spatial chord.
    fn edge(&self, u: &Q, upper: bool, fuel: &mut usize) -> Check<Vec<Q>> {
        if self.splines.is_empty() {
            return Ok(self.linear_row(u));
        }
        let i = self.keys.partition_point(|(t, _)| t <= u) - 1;
        let (a, x) = &self.keys[i];
        if u == a {
            return Ok(x.clone());
        }
        let (b, y) = &self.keys[i + 1];
        let (f, _) = spline::progress(self.splines.get(i), (u - a) / (b - a), false, fuel)?;
        let f = if upper { f.hi } else { f.lo };
        Ok(x.iter().zip(y).map(|(l, r)| l + (r - l) * &f).collect())
    }

    fn sample(
        &self,
        u: &Q,
        left: bool,
        moving: bool,
        fuel: &mut usize,
    ) -> Check<(Vec<Range>, Vec<Range>)> {
        let Some(Clock { period: d, .. }) = self.clock.as_ref() else {
            let v = &self.keys[0].1;
            return Ok((
                v.iter().cloned().map(Range::point).collect(),
                if moving {
                    vec![scalar(0); v.len()]
                } else {
                    vec![]
                },
            ));
        };
        let i = self
            .keys
            .partition_point(|(t, _)| t < u || (!left && t == u))
            .clamp(1, self.keys.len() - 1)
            - 1;
        let (a, x) = &self.keys[i];
        let (b, y) = &self.keys[i + 1];
        let span = b - a;
        let (f, rate) =
            spline::progress(self.splines.get(i), (u - a) / &span, moving && x != y, fuel)?;
        let mut row = Vec::with_capacity(x.len());
        let mut slopes = vec![];
        for (l, r) in x.iter().zip(y) {
            let diff = r - l;
            row.push(interpolate(l, &diff, &f)?);
            if moving {
                slopes.push(interpolate(&Q::zero(), &(diff / (&span * d)), &rate)?);
            }
        }
        Ok((row, slopes))
    }

    pub(super) fn phase(&self, t: &Q, left: bool) -> Phase {
        self.clock
            .as_ref()
            .map_or_else(|| Phase::Active(int(0)), |c| c.phase(t, left))
    }
    pub(super) fn at(
        &self,
        phase: &Phase,
        left: bool,
        moving: bool,
        fuel: &mut usize,
    ) -> Check<(Vec<Range>, Vec<Range>)> {
        let row = match phase {
            Phase::Active(u) => return self.sample(u, left, moving, fuel),
            Phase::Underlying => &self.before,
            Phase::Held => &self.keys.last().unwrap().1,
        };
        Ok((
            row.iter().cloned().map(Range::point).collect(),
            if moving {
                vec![scalar(0); row.len()]
            } else {
                vec![]
            },
        ))
    }
    pub(super) fn row(&self, u: &Phase, fuel: &mut usize) -> Check<Vec<Range>> {
        Ok(self.at(u, false, false, fuel)?.0)
    }

    pub(super) fn segments(
        &self,
        time: &Range,
        fuel: &mut usize,
        mut visit: impl FnMut(&[Q], &[Q]) -> Check<()>,
    ) -> Check<()> {
        let Some(clock) = &self.clock else {
            let v = &self.keys[0].1;
            return visit(v, v);
        };
        if time.lo < clock.begin {
            visit(&self.before, &self.before)?;
            if time.hi < clock.begin {
                return Ok(());
            }
        }
        let shifted = Range {
            lo: (&time.lo - &clock.begin).max(int(0)),
            hi: &time.hi - &clock.begin,
        };
        phases(&shifted, clock, |lo, hi| {
            let first = self.keys.partition_point(|(t, _)| *t <= lo);
            let mut prev = self.edge(&lo, false, fuel)?;
            for (t, v) in &self.keys[first..] {
                if *t >= hi {
                    break;
                }
                charge(fuel, 5)?;
                visit(&prev, v)?;
                prev.clone_from(v);
            }
            charge(fuel, 5)?;
            visit(&prev, &self.edge(&hi, true, fuel)?)
        })
    }
}
pub(super) fn interpolate(a: &Q, d: &Q, f: &Range) -> Check<Range> {
    let l = a + d * &f.lo;
    if f.lo == f.hi {
        return Range::point(l).bounded();
    }
    let r = a + d * &f.hi;
    if l <= r {
        Range { lo: l, hi: r }
    } else {
        Range { lo: r, hi: l }
    }
    .bounded()
}
fn phases(time: &Range, clock: &Clock, mut visit: impl FnMut(Q, Q) -> Check<()>) -> Check<()> {
    let a = &time.lo / &clock.period;
    let b = &time.hi / &clock.period;
    if !clock.repeats() {
        return visit(a.min(Q::one()), b.min(Q::one()));
    }
    let start = &a - a.floor();
    let end = &b - b.floor();
    if &b - &a >= Q::one() {
        visit(Q::zero(), Q::one())
    } else if start > end {
        visit(start, Q::one())?;
        visit(Q::zero(), end)
    } else {
        visit(start, end)
    }
}
