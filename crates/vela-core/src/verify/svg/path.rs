//! Decode path commands on demand for contours, pose comparisons and anchors.
use super::*;
use crate::model::path_commands::Commands;
use num_traits::{Signed, Zero};
type XY = [Q; 2];
type Segment = Vec<XY>;
#[derive(PartialEq)]
enum Mode {
    Contour,
    Enclosure,
    Endpoints,
}

pub(in crate::verify) fn path(s: &str, fuel: &mut usize) -> Check<Vec<Segment>> {
    path_with_signature(s, fuel, &mut Vec::new())
}

pub(in crate::verify) fn path_with_signature(
    s: &str,
    fuel: &mut usize,
    signature: &mut Vec<(u8, bool)>,
) -> Check<Vec<Segment>> {
    let mut out = vec![];
    walk(s, fuel, signature, Mode::Contour, |segment| {
        out.push(segment)
    })?;
    Ok(out)
}

// For excluding a layer from a point probe only. These points enclose
// the path and must never be interpreted as its actual boundary.
pub(in crate::verify) fn path_enclosure(s: &str, fuel: &mut usize) -> Check<Vec<Point>> {
    let mut out = vec![];
    walk(s, fuel, &mut vec![], Mode::Enclosure, |segment| {
        out.extend(segment.into_iter().map(|p| p.map(Range::point)));
    })?;
    Ok(out)
}

pub(in crate::verify) fn endpoints(
    s: &str,
    fuel: &mut usize,
    signature: &mut Vec<(u8, bool)>,
) -> Check<(XY, XY)> {
    walk(s, fuel, signature, Mode::Endpoints, |_| {})
}

// Endpoints require a single open subpath but allow arbitrary arcs.
// Keep their coordinate checks and charges even when skipping control nets.
fn walk(
    s: &str,
    fuel: &mut usize,
    signature: &mut Vec<(u8, bool)>,
    mode: Mode,
    mut emit: impl FnMut(Segment),
) -> Check<(XY, XY)> {
    let mut reader = Commands::new(s, 0);
    let endpoints = mode == Mode::Endpoints;
    let parse = if endpoints {
        crate::verify::artifact::coord
    } else {
        decimal
    };
    let mut p = [Q::zero(), Q::zero()];
    let mut start = p.clone();
    let mut previous: Option<(u8, XY)> = None;
    loop {
        let mut coords = vec![];
        let Some(cmd) = reader.next_with(|s| coords.push(parse(s))).map_err(|_| {
            if endpoints {
                "Invalid SVG path"
            } else {
                "Invalid path data"
            }
        })?
        else {
            break;
        };
        charge(fuel, 4 + coords.len())?;
        if endpoints && (cmd.op == b'Z' || (cmd.op == b'M') != signature.is_empty()) {
            return Err("Expected one open SVG subpath".into());
        }
        signature.push((cmd.op, cmd.relative));
        let v = coords.into_iter().collect::<Check<Vec<_>>>()?;
        let coord = |i: usize, axis: usize| {
            if cmd.relative {
                &v[i] + &p[axis]
            } else {
                v[i].clone()
            }
        };
        let pt = |i| [coord(i, 0), coord(i + 1, 1)];
        let smooth = |op| match &previous {
            Some((kind, q)) if *kind == op => std::array::from_fn(|j| int(2) * &p[j] - &q[j]),
            _ => p.clone(),
        };
        let end = match cmd.op {
            b'Z' => start.clone(),
            b'H' => [coord(0, 0), p[1].clone()],
            b'V' => [p[0].clone(), coord(0, 1)],
            _ => pt(v.len() - 2),
        };
        if cmd.op == b'M' {
            start = end.clone();
        }
        if endpoints {
            p = end;
            continue;
        }
        let segment = match cmd.op {
            b'M' => vec![end],
            b'Z' | b'L' | b'H' | b'V' => vec![p.clone(), end],
            b'C' => vec![p.clone(), pt(0), pt(2), end],
            b'S' => vec![p.clone(), smooth(b'C'), pt(0), end],
            b'Q' => vec![p.clone(), pt(0), end],
            b'T' => vec![p.clone(), smooth(b'Q'), end],
            b'A' if mode == Mode::Enclosure && v[0] == v[1] && v[0] >= int(0) => {
                // A circular arc stays within one diameter of its start.
                // SVG enlarges an undersized diameter to the chord length.
                let d = (&v[0] * int(2)).max((&end[0] - &p[0]).abs() + (&end[1] - &p[1]).abs());
                vec![
                    [&p[0] - &d, &p[1] - &d],
                    [&p[0] - &d, &p[1] + &d],
                    [&p[0] + &d, &p[1] - &d],
                    [&p[0] + &d, &p[1] + &d],
                    end,
                ]
            }
            _ => return Err("Cannot bound changing elliptical arc paths".into()),
        };
        previous = match segment.len() {
            3 => Some((b'Q', segment[1].clone())),
            4 => Some((b'C', segment[2].clone())),
            _ => None,
        };
        p = segment.last().unwrap().clone();
        emit(segment);
    }
    Ok((start, p))
}
pub(in crate::verify) fn points(s: &str, fuel: &mut usize) -> Check<Vec<Segment>> {
    let mut out = vec![];
    pairs(s, fuel, |p| out.push(vec![p]))?;
    Ok(out)
}
pub(in crate::verify) fn point_endpoints(
    s: &str,
    fuel: &mut usize,
    signature: &mut Vec<(u8, bool)>,
) -> Check<(XY, XY)> {
    let mut last = [Q::zero(), Q::zero()];
    let mut first = last.clone();
    pairs(s, fuel, |p| {
        if signature.is_empty() {
            first = p.clone();
        }
        signature.push((b'L', false));
        last = p;
    })?;
    Ok((first, last))
}
fn pairs(s: &str, fuel: &mut usize, mut emit: impl FnMut(XY)) -> Check<()> {
    let mut x = None;
    for token in s
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|v| !v.is_empty())
    {
        charge(fuel, 1)?;
        let value = decimal(token)?;
        if let Some(x) = x.take() {
            emit([x, value]);
        } else {
            x = Some(value);
        }
    }
    if x.is_some() {
        return Err("Invalid SVG points".into());
    }
    Ok(())
}
