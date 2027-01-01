//! Relative motion of two anchors on a common time interval. On each linear
//! piece the position is a sum of R(a + b*u) (p + u*q), 0 <= u <= 1.
//! Use the same u on both sides and cancel coefficients before taking ranges.
use super::{charge, include, int, Check, Kind, Point, Range, Track, Q};
use crate::verify::artifact;
use num_traits::{Signed, ToPrimitive, Zero};
use std::collections::{BTreeMap, BTreeSet};

type Anchor<'a> = (&'a [&'a Track], &'a Point);
type Vector = [Q; 2];
type Terms = BTreeMap<(Q, Q), [Vector; 2]>;

// Rotate the vector by a *constant* number of quarter turns. Never reduce the
// angular change modulo a turn: 0 -> 360 and 0 -> 0 trace different paths.
fn add(terms: &mut Terms, angles: &Vector, values: [&[Q]; 2], sign: i32) {
    if values.iter().all(|v| v[0].is_zero() && v[1].is_zero()) {
        return;
    }
    let turns = (&angles[0] / int(90)).floor();
    let key = (&angles[0] - &turns * int(90), &angles[1] - &angles[0]);
    let k = (&turns - (&turns / int(4)).floor() * int(4))
        .to_integer()
        .to_u8()
        .unwrap();
    for (out, v) in terms.entry(key).or_default().iter_mut().zip(values) {
        let s = int(sign);
        let (x, y) = (&v[0] * &s, &v[1] * s);
        let (x, y) = match k {
            0 => (x, y),
            1 => (-y, x),
            2 => (-x, -y),
            _ => (y, -x),
        };
        out[0] += x;
        out[1] += y;
    }
}

fn accumulate(terms: &mut Terms, (chain, p): Anchor<'_>, start: &Q, end: &Q, sign: i32) {
    let mut angles = [Q::zero(), Q::zero()];
    // Traverse from parent to child. Each translation is expressed in the
    // current basis. A pivot contributes T(c) R(theta) T(-c).
    for t in chain.iter().rev() {
        let (a, b) = if let Some(c) = &t.clock {
            let a = (start - &c.begin) / &c.period;
            let b = (end - &c.begin) / &c.period;
            if c.repeats() {
                let cycle = a.floor();
                (t.linear_row(&(a - &cycle)), t.linear_row(&(b - cycle)))
            } else {
                (t.linear_row(&a.min(int(1))), t.linear_row(&b.min(int(1))))
            }
        } else {
            (t.keys[0].1.clone(), t.keys[0].1.clone())
        };
        if t.kind == Kind::Translate {
            add(terms, &angles, [&a, &b], sign);
        } else {
            let pivot = [&a[1..], &b[1..]];
            add(terms, &angles, pivot, sign);
            angles[0] += &a[0];
            angles[1] += &b[0];
            add(terms, &angles, pivot, -sign);
        }
    }
    let point = [p[0].lo.clone(), p[1].lo.clone()];
    add(terms, &angles, [&point, &point], sign);
}

// For several different angular velocities keep the shared clock. Linear
// interpolation on [0,1] has vector error at most sup ||f''|| / 8.
// For R(a+b*u)(p+u*(q-p)) this is bounded by
// (b² max(||p||, ||q||) + 2 |b| ||q-p||) / 8, with b in radians.
// This captures e.g. a circular arc compared with its encoded chord.
fn chord(terms: &Terms, fuel: &mut usize) -> Check<Range> {
    let mut ends: [[Range; 2]; 2] =
        std::array::from_fn(|_| std::array::from_fn(|_| super::scalar(0)));
    let mut curvature = Q::zero();
    let norm = |p: &Vector| {
        Range::point(artifact::dot(p, p))
            .bounded()?
            .sqrt()
            .map(|v| v.hi)
    };
    for ((a, b), [p, q]) in terms {
        charge(fuel, 64)?;
        if !b.is_zero() {
            let w = b.abs() * super::trajectory::pi().hi / int(180);
            curvature +=
                w.pow(2) * norm(p)?.max(norm(q)?) + int(2) * w * norm(&artifact::sub(q, p))?;
        }
        for (out, (angle, v)) in ends.iter_mut().zip([(a.clone(), p), (a + b, q)]) {
            let (s, c) = super::rotation(&Range::point(angle))?;
            let [x, y] = v.clone().map(Range::point);
            out[0] = out[0].add(&c.mul(&x)?.sub(&s.mul(&y)?)?)?;
            out[1] = out[1].add(&s.mul(&x)?.add(&c.mul(&y)?)?)?;
        }
    }
    // Rational centres and their enclosing radii bound both endpoints.
    // Each interpolated centre deviates by at most the larger radius.
    let mut slack = Q::zero();
    let [p, q] = ends.map(|row| {
        let mut error = Q::zero();
        let pt = row.map(|v| {
            error += &v.hi - &v.lo;
            (&v.lo + &v.hi) / int(2)
        });
        slack = slack.clone().max(error / int(2));
        pt
    });
    let err = curvature / int(8) + slack;
    let [(_, a), (_, lo), (_, b)] = artifact::segment(&p, &q);
    let d = Range { lo, hi: a.max(b) }.bounded()?.sqrt()?;
    Range {
        lo: (d.lo - &err).max(int(0)).pow(2),
        hi: (d.hi + err).pow(2),
    }
    .bounded()
}

// Unsupported or expensive partitions fall back to ordinary interval bounds.
pub(in crate::verify) fn distance(
    left: Anchor<'_>,
    right: Anchor<'_>,
    time: &Range,
    fuel: &mut usize,
    peak_time: &mut Option<Q>,
) -> Check<Option<Range>> {
    let tracks = || left.0.iter().chain(right.0).copied();
    if left.1.iter().chain(right.1).any(|v| v.lo != v.hi)
        || tracks()
            .any(|t| !t.splines.is_empty() || !matches!(t.kind, Kind::Translate | Kind::Rotate))
    {
        return Ok(None);
    }
    // Keep pre-activation states in the interval solver.
    if tracks().any(|t| t.clock.as_ref().is_some_and(|c| c.begin > time.lo)) {
        return Ok(None);
    }
    let mut clocks = tracks().filter_map(|t| t.clock.as_ref());
    // The whole closed period includes both sides of the reset.
    let (lo, hi) = match clocks.next() {
        Some(c)
            if c.repeats()
                && clocks.all(|x| x.repeats() && x.period == c.period)
                && &time.hi - &time.lo >= c.period =>
        {
            (time.lo.clone(), &time.lo + &c.period)
        }
        Some(_) => (time.lo.clone(), time.hi.clone()),
        None if tracks().any(|t| t.kind == Kind::Rotate) => (Q::zero(), Q::zero()),
        None => return Ok(None),
    };

    let mut knots = BTreeSet::new();
    let mut reset = lo == hi;
    let count = tracks().count();
    for t in tracks() {
        let Some(c) = &t.clock else { continue };
        let period = &c.period;
        let a = (&lo - &c.begin) / period;
        let mut b = (&hi - &c.begin) / period;
        if c.repeats() {
            reset |= b.is_integer();
        } else {
            b = b.min(int(1));
        }
        let mut cycle = a.floor();
        if &b - &cycle > int(2049) {
            return Ok(None);
        }
        while cycle < b {
            let start = &a - &cycle;
            let first = t.keys.partition_point(|(u, _)| *u <= start);
            for (u, _) in &t.keys[first..] {
                let t = (&cycle + u) * period + &c.begin;
                if t >= hi {
                    break;
                }
                charge(fuel, 1)?;
                knots.insert(t);
                // Avoid a quadratic expansion of unrelated animation clocks.
                if knots.len().saturating_mul(count) > 65536 {
                    return Ok(None);
                }
            }
            cycle += int(1);
        }
    }
    let mut bounds: Option<Range> = None;
    let mut piece = |start: &Q, end: &Q| -> Check<bool> {
        charge(fuel, 8 * count + 1)?;
        let mut terms = Terms::new();
        accumulate(&mut terms, left, start, end, 1);
        accumulate(&mut terms, right, start, end, -1);
        terms.retain(|_, v| v.iter().flatten().any(|x| !x.is_zero()));
        if terms.len() > 1 {
            if terms.len() > 8 {
                return Ok(false);
            }
            let d = chord(&terms, fuel)?;
            if bounds.as_ref().is_none_or(|b| d.hi > b.hi) {
                *peak_time = Some((start + end) / int(2));
            }
            let hull = bounds.get_or_insert_with(|| d.clone());
            include(hull, &d.lo);
            include(hull, &d.hi);
            return Ok(true);
        }
        // An isolated remaining rotation preserves the norm. The minimum
        // of a linear vector's squared length may occur inside the segment.
        let [p, q] = terms.into_values().next().unwrap_or_default();
        for (u, v) in artifact::segment(&p, &q) {
            if bounds.as_ref().is_none_or(|b| v > b.hi) {
                *peak_time = Some(start + u * (end - start));
            }
            include(bounds.get_or_insert_with(|| Range::point(v.clone())), &v);
        }
        Ok(true)
    };
    let mut prev = &lo;
    for next in knots.iter().chain([&hi]) {
        if prev != next && !piece(prev, next)? {
            return Ok(None);
        }
        prev = next;
    }
    // The last piece ends at the left limit. Check the actual endpoint too.
    if reset && !piece(&hi, &hi)? {
        return Ok(None);
    }
    bounds.map(|r| r.bounded()?.sqrt()).transpose()
}
