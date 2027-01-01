use super::*;
use crate::verify::artifact::coord;

const MAX_KEYS: usize = 2049;

// Keep one extra field so the count check rejects oversized tracks.
fn fields(raw: &str) -> impl Iterator<Item = &str> {
    raw.split(';').take(MAX_KEYS + 1)
}

pub(in crate::verify) fn coordinates(raw: &str) -> Check<Vec<Q>> {
    fields(raw).map(|s| coord(s.trim())).collect()
}

pub(in crate::verify) fn key_times(a: &Node, n: usize) -> Check<Vec<Q>> {
    if !(2..=MAX_KEYS).contains(&n) {
        return Err("Unsupported keyframe count".into());
    }
    let Some(t) = a.attrs.get("keyTimes") else {
        return Ok((0..n).map(|i| int(i) / int(n - 1)).collect());
    };
    let times = coordinates(t)?;
    if times.len() != n
        || !times[0].is_zero()
        || !times[n - 1].is_one()
        || times.windows(2).any(|p| p[0] >= p[1])
    {
        return Err("Expected increasing keyTimes from 0 to 1".into());
    }
    Ok(times)
}
// Geometry, state and transform tracks have different optional attributes.
pub(super) fn allowed(a: &Node, extra: &[&str]) -> bool {
    a.attrs.keys().all(|k| {
        extra.contains(&k.as_str())
            || matches!(
                k.as_str(),
                "attributeName"
                    | "values"
                    | "from"
                    | "to"
                    | "dur"
                    | "keyTimes"
                    | "keySplines"
                    | "calcMode"
                    | "begin"
                    | "repeatCount"
                    | "fill"
                    | "id"
            )
    })
}

// Event discovery also scans unrelated tracks. Leave validation to the
// consumer of a selected attribute so unrelated SVG stays lazy.
pub(super) fn raw_values(a: &Node) -> Vec<&str> {
    match a.attrs.get("values") {
        Some(v) => fields(v).collect(),
        None => vec![get(a, "from"), get(a, "to")],
    }
}

pub(super) fn values(a: &Node) -> Check<Vec<&str>> {
    let has = |key: &str| a.attrs.contains_key(key);
    match (has("values"), has("from"), has("to")) {
        (true, false, false) | (false, true, true) => Ok(raw_values(a)),
        _ => Err("Expected values or from/to".into()),
    }
}

pub(super) fn grid(a: &Node, count: usize) -> Check<(Vec<Q>, Vec<Spline>)> {
    Ok((key_times(a, count)?, spline::read(a, count)?))
}

type Samples<'a> = (Option<Clock>, Vec<(Q, &'a str)>, Vec<Spline>);
pub(in crate::verify) fn samples<'a>(
    n: &'a Node,
    key: &str,
    default: &'a str,
) -> Check<Samples<'a>> {
    let mut anim = n
        .children
        .iter()
        .filter(|a| a.name == "animate" && get(a, "attributeName") == key);
    let Some(a) = anim.next() else {
        return Ok((
            None,
            vec![(Q::zero(), n.attrs.get(key).map_or(default, String::as_str))],
            vec![],
        ));
    };
    if anim.next().is_some() || !allowed(a, &[]) {
        return Err(format!("Expected one animation of {key}"));
    }
    let d = Clock::track(a)?;
    let rows = values(a)?;
    let (times, splines) = grid(a, rows.len())?;
    let mut rows: Vec<_> = times.into_iter().zip(rows).collect();
    if d.begin > int(0) {
        rows.insert(
            0,
            (int(0), n.attrs.get(key).map_or(default, String::as_str)),
        );
    }
    Ok((Some(d), rows, splines))
}

pub(in crate::verify) fn axis(n: &Node, key: &str, fuel: &mut usize) -> Check<Track> {
    let (d, rows, splines) = samples(n, key, if key == "opacity" { "1" } else { "0" })?;
    charge(fuel, rows.len())?;
    let rows = rows
        .into_iter()
        .map(|(u, s)| Ok((u, vec![coord(s.trim())?])))
        .collect::<Check<_>>()?;
    Ok(Track::new(Kind::Translate, rows, d, splines))
}
