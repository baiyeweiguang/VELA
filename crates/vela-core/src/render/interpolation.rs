//! Decide whether the browser can safely interpolate two projected paths.
//! Equal command strings alone do not rule out a reversed edge or swapped ring.
use super::*;
use crate::{Result, Vm};

fn commands(path: &str) -> impl Iterator<Item = u8> + '_ {
    path.bytes().filter(u8::is_ascii_alphabetic)
}

pub(super) fn same_signature(a: Option<&Payload>, b: Option<&Payload>) -> bool {
    match (a, b) {
        (Some(Payload::Path(a)), Some(Payload::Path(b))) => commands(a).eq(commands(b)),
        (Some(Payload::Anchor(..)), Some(Payload::Anchor(..))) | (None, None) => true,
        _ => false,
    }
}

fn point(pair: &str) -> Option<[f64; 2]> {
    let (x, y) = pair.split_once(' ')?;
    Some([x.parse().ok()?, y.parse().ok()?])
}

fn endpoints(path: &str) -> impl Iterator<Item = (u8, &str)> {
    let mut parts = path.split(['M', 'L', 'Z', 'A']).skip(1);
    commands(path).map(move |op| (op, parts.next().unwrap_or_default()))
}

pub(super) fn compatible(a: &str, b: &str) -> bool {
    if !commands(a).eq(commands(b)) {
        return false;
    }
    if a.contains('A') {
        return a
            .split('A')
            .skip(1)
            .zip(b.split('A').skip(1))
            .all(|(old, new)| {
                let mut x = old.split(' ').skip(2);
                let mut y = new.split(' ').skip(2);
                let angle =
                    |s: Option<&str>| s.and_then(|v| v.parse::<f64>().ok()).unwrap_or(f64::NAN);
                (angle(x.next()) - angle(y.next())).abs() <= 90. && x.take(2).eq(y.take(2))
            });
    }
    let mut old = [0.; 2];
    let mut new = [0.; 2];
    for ((op, p), (_, q)) in endpoints(a).zip(endpoints(b)) {
        if op == b'Z' {
            continue;
        }
        let (Some(x), Some(y)) = (point(p), point(q)) else {
            return false;
        };
        if op == b'L' && (x[0] - old[0]) * (y[0] - new[0]) + (x[1] - old[1]) * (y[1] - new[1]) <= 0.
        {
            return false;
        }
        old = x;
        new = y;
    }
    true
}

fn arc_args(path: &str) -> impl Iterator<Item = &str> {
    path.split('A').skip(1).map(|s| {
        let end = s.match_indices(' ').nth(4).map_or(0, |x| x.0);
        &s[..end]
    })
}

fn vertices(path: &str) -> impl Iterator<Item = [f64; 2]> + '_ {
    endpoints(path).filter_map(|(op, args)| match op {
        b'A' => point(args.splitn(6, ' ').nth(5)?),
        b'M' | b'L' => point(args),
        _ => None,
    })
}

pub(super) fn interpolates(
    vm: &mut Vm,
    at: usize,
    a: Option<&Payload>,
    m: Option<&Payload>,
    b: Option<&Payload>,
    f: f64,
) -> Result<bool> {
    if a == m && m == b {
        return Ok(true);
    }
    let limit = vm
        .options
        .visual_error
        .filter(|&v| v > 0.)
        .unwrap_or(0.25)
        .min(0.25);
    let fits = |a: [f64; 2], m: [f64; 2], b: [f64; 2]| {
        let d = |i: usize| a[i] * (1. - f) + b[i] * f - m[i];
        norm(d(0), d(1), 0.) <= limit
    };
    match (a, m, b) {
        (Some(Payload::Anchor(x, y)), Some(Payload::Anchor(u, v)), Some(Payload::Anchor(r, s))) => {
            let pair =
                |x: &str, y: &str| [x.parse().unwrap_or(f64::NAN), y.parse().unwrap_or(f64::NAN)];
            Ok(fits(pair(x, y), pair(u, v), pair(r, s)))
        }
        (Some(Payload::Path(a)), Some(Payload::Path(m)), Some(Payload::Path(b))) => {
            vm.charge(at, 1 + (a.len() + m.len() + b.len()) / 8, 0)?;
            if !compatible(a, m) || !compatible(m, b) || !compatible(a, b) {
                return Ok(false);
            }
            if a.contains('A') && (!arc_args(a).eq(arc_args(m)) || !arc_args(m).eq(arc_args(b))) {
                return Ok(false);
            }
            Ok(vertices(a)
                .zip(vertices(m))
                .zip(vertices(b))
                .all(|((x, y), z)| fits(x, y, z)))
        }
        _ => Ok(false),
    }
}

// Choose the nearest starting vertex without reversing or exchanging rings.
pub(super) fn align_ring(vm: &mut Vm, at: usize, path: &mut String, previous: &str) -> Result<()> {
    if previous == path
        || path.matches('M').count() != 1
        || previous.matches('M').count() != 1
        || path.matches('L').count() != previous.matches('L').count()
    {
        return Ok(());
    }
    vm.charge(at, 1 + path.len() / 4, 16 * path.len())?;
    let Some([x, y]) = vertices(previous).next() else {
        return Ok(());
    };
    let mut nearest = 0;
    let mut distance = f64::INFINITY;
    for (i, [u, v]) in vertices(path).enumerate() {
        let d = norm(x - u, y - v, 0.);
        if d < distance {
            nearest = i;
            distance = d;
        }
    }
    if nearest != 0 {
        let mut points: Vec<_> = path[1..path.len() - 1].split('L').collect();
        points.rotate_left(nearest);
        *path = format!("M{}Z", points.join("L"));
    }
    Ok(())
}
