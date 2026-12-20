//! Relative motion of two anchors on a common time interval. On each linear
//! piece the position is a sum of R(a + b*u) (p + u*q), 0 <= u <= 1.
//! Use the same u on both sides and cancel coefficients before taking ranges.
use super::{charge, include, int, Check, Kind, Point, Range, Track, Q};
use crate::verify::artifact;
use num_traits::{ToPrimitive, Zero};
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
        let (a, b) = if let Some(d) = &t.period {
            let cycle = (start / d).floor();
            (t.row(&(start / d - &cycle)), t.row(&(end / d - cycle)))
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

// Unsupported or expensive partitions fall back to ordinary interval bounds.
pub(super) fn distance(
    left: Anchor<'_>,
    right: Anchor<'_>,
    time: &Range,
    fuel: &mut usize,
) -> Check<Option<Range>> {
    let tracks = || left.0.iter().chain(right.0).copied();
    if left.1.iter().chain(right.1).any(|v| v.lo != v.hi)
        || tracks().any(|t| !matches!(t.kind, Kind::Translate | Kind::Rotate))
    {
        return Ok(None);
    }
    let mut periods = tracks().filter_map(|t| t.period.as_ref());
    // The whole closed period includes both sides of the reset.
    let (lo, hi) = match periods.next() {
        Some(d) if periods.all(|p| p == d) && &time.hi - &time.lo >= *d => (Q::zero(), d.clone()),
        Some(_) => (time.lo.clone(), time.hi.clone()),
        None if tracks().any(|t| t.kind == Kind::Rotate) => (Q::zero(), Q::zero()),
        None => return Ok(None),
    };

    let mut knots = BTreeSet::new();
    let mut reset = lo == hi;
    let count = tracks().count();
    for t in tracks() {
        let Some(period) = &t.period else { continue };
        let a = &lo / period;
        let b = &hi / period;
        reset |= b.is_integer();
        let mut cycle = a.floor();
        if &b - &cycle > int(2049) {
            return Ok(None);
        }
        while cycle < b {
            let start = &a - &cycle;
            let first = t.keys.partition_point(|(u, _)| *u <= start);
            for (u, _) in &t.keys[first..] {
                let t = (&cycle + u) * period;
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
    let mut bounds = None;
    let mut piece = |start: &Q, end: &Q| -> Check<bool> {
        charge(fuel, 8 * count + 1)?;
        let mut terms = Terms::new();
        accumulate(&mut terms, left, start, end, 1);
        accumulate(&mut terms, right, start, end, -1);
        terms.retain(|_, v| v.iter().flatten().any(|x| !x.is_zero()));
        if terms.len() > 1 {
            return Ok(false);
        }
        // An isolated remaining rotation preserves the norm. The minimum
        // of a linear vector's squared length may occur inside the segment.
        let [p, q] = terms.into_values().next().unwrap_or_default();
        for (_, v) in artifact::segment(&p, &q) {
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
