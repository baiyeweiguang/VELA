//! Shortest compatible polylines for SMIL. Work in integer coordinates on the
//! original decimal grid so that relative moves cannot introduce drift.
use super::{paths::fmt, Clock};
use crate::{builtins::decimal, Result, Vm};

struct Path {
    commands: Vec<u8>,
    points: Vec<[i128; 2]>,
}

fn coordinate(text: &str, digits: usize) -> Option<i128> {
    let (whole, frac) = text.split_once('.').unwrap_or((text, ""));
    let pad = digits.checked_sub(frac.len())?;
    let n = format!("{whole}{frac}")
        .parse::<i128>()
        .ok()?
        .checked_mul(10i128.pow(pad as u32))?;
    // Deltas between any two supported coordinates must also be representable.
    (n.unsigned_abs() < 1 << 126).then_some(n)
}

fn parse(s: &str, digits: usize) -> Option<Path> {
    if !s.starts_with('M') {
        return None;
    }
    let mut commands = Vec::new();
    let mut points = Vec::new();
    let mut data = s;
    while !data.is_empty() {
        let op = data.as_bytes()[0];
        data = data.get(1..)?;
        commands.push(op);
        if op == b'Z' {
            continue;
        }
        if !matches!(op, b'M' | b'L') {
            return None;
        }
        let end = data.find(['M', 'L', 'Z']).unwrap_or(data.len());
        let (x, y) = data[..end].split_once(' ')?;
        points.push([coordinate(x, digits)?, coordinate(y, digits)?]);
        data = &data[end..];
    }
    Some(Path { commands, points })
}

pub(super) fn projected_points(
    vm: &mut Vm,
    at: usize,
    data: &str,
) -> Result<Option<Vec<(u8, f64, f64)>>> {
    vm.charge(at, 1 + data.len() / 4, data.len() * 20)?;
    let digits = vm.options.projection_digits;
    let Some(path) = parse(data, digits) else {
        return Ok(None);
    };
    let unit = 10f64.powi(digits as i32);
    let mut points = path.points.into_iter();
    Ok(Some(
        path.commands
            .into_iter()
            .map(|cmd| {
                if cmd == b'Z' {
                    return (cmd, 0., 0.);
                }
                let [x, y] = points.next().unwrap();
                (cmd, x as f64 / unit, y as f64 / unit)
            })
            .collect(),
    ))
}

fn number(n: i128, digits: usize) -> String {
    if n == 0 || digits == 0 {
        return n.to_string();
    }
    let mut s = format!("{:0digits$}", n.unsigned_abs());
    s.insert(s.len() - digits, '.');
    let mut end = s.len();
    while s.as_bytes()[end - 1] == b'0' {
        end -= 1;
    }
    if s.as_bytes()[end - 1] == b'.' {
        end -= 1;
    }
    s.truncate(end);
    if n < 0 {
        s.insert(0, '-');
    }
    s
}

fn sep(decimal: bool, next: &str) -> &'static str {
    if next.starts_with('-') || decimal && next.starts_with('.') {
        ""
    } else {
        " "
    }
}

struct Link {
    parent: Option<usize>,
    parts: Vec<String>,
}

struct State {
    cost: usize,
    skip: u8,
    tails: Vec<bool>,
    link: Option<usize>,
}

// Each state records which command could be omitted next. Retain only the
// cheapest prefix for that state, with a backpointer for reconstruction.
fn encode(paths: &[&Path], digits: usize) -> Vec<String> {
    let count = paths.len();
    let mut prev = vec![[0; 2]; count];
    let mut start = prev.clone();
    let mut states = vec![State {
        cost: 0,
        skip: 0,
        tails: Vec::new(),
        link: None,
    }];
    let mut links = Vec::new();
    let mut pos = 0;
    for &op in &paths[0].commands {
        let best = states.iter().min_by_key(|s| s.cost).unwrap();
        if op == b'Z' {
            let link = Some(links.len());
            links.push(Link {
                parent: best.link,
                parts: vec!["Z".into(); count],
            });
            states = vec![State {
                cost: best.cost + count,
                skip: 0,
                tails: Vec::new(),
                link,
            }];
            prev.clone_from(&start);
            continue;
        }
        let points: Vec<_> = paths.iter().map(|p| p.points[pos]).collect();
        let mut options = vec![op];
        if op == b'L' {
            if points.iter().zip(&prev).all(|(x, y)| x[1] == y[1]) {
                options.push(b'H');
            }
            if points.iter().zip(&prev).all(|(x, y)| x[0] == y[0]) {
                options.push(b'V');
            }
        }
        let mut next = Vec::new();
        for relative in [false, true] {
            if relative && pos == 0 {
                continue;
            }
            let pairs: Vec<_> = points
                .iter()
                .zip(&prev)
                .map(|(p, q)| {
                    let value =
                        |i: usize| number(if relative { p[i] - q[i] } else { p[i] }, digits);
                    (value(0), value(1))
                })
                .collect();
            for &action in &options {
                let cmd = if relative {
                    action.to_ascii_lowercase()
                } else {
                    action
                };
                let mut parts = Vec::with_capacity(count);
                let mut tails = Vec::with_capacity(count);
                for (a, b) in &pairs {
                    let args = match action {
                        b'H' => a.clone(),
                        b'V' => b.clone(),
                        _ => format!("{a}{}{b}", sep(a.contains('.'), b)),
                    };
                    tails.push(if action == b'H' { a } else { b }.contains('.'));
                    parts.push(args);
                }
                let mut parent = best.link;
                let mut cost = best.cost + count + parts.iter().map(String::len).sum::<usize>();
                let mut implicit = false;
                if let Some(state) = states.iter().find(|s| s.skip == cmd) {
                    let size = state.cost
                        + state
                            .tails
                            .iter()
                            .zip(&parts)
                            .map(|(&tail, arg)| sep(tail, arg).len() + arg.len())
                            .sum::<usize>();
                    if size <= cost {
                        cost = size;
                        parent = state.link;
                        implicit = true;
                        for (&tail, arg) in state.tails.iter().zip(&mut parts) {
                            if !sep(tail, arg).is_empty() {
                                arg.insert(0, ' ');
                            }
                        }
                    }
                }
                if !implicit {
                    for arg in &mut parts {
                        arg.insert(0, cmd as char);
                    }
                }
                let skip = match cmd {
                    b'M' => b'L',
                    b'm' => b'l',
                    v => v,
                };
                next.push(State {
                    cost,
                    skip,
                    tails,
                    link: Some(links.len()),
                });
                links.push(Link { parent, parts });
            }
        }
        states = next;
        prev = points;
        if op == b'M' {
            start.clone_from(&prev);
        }
        pos += 1;
    }
    let mut link = states.iter().min_by_key(|s| s.cost).unwrap().link;
    let mut chunks = Vec::new();
    while let Some(i) = link {
        chunks.push(i);
        link = links[i].parent;
    }
    let mut result = vec![String::new(); count];
    for i in chunks.into_iter().rev() {
        for (out, part) in result.iter_mut().zip(&links[i].parts) {
            out.push_str(part);
        }
    }
    result
}

fn read(vm: &mut Vm, at: usize, values: &[String], digits: usize) -> Result<Option<Vec<Path>>> {
    let size: usize = values.iter().map(String::len).sum();
    vm.charge(at, values.len() + size / 8, values.len() * 96 + size * 4)?;
    if values.iter().any(|s| s.contains('A')) {
        return Ok(None);
    }
    let vertices: usize = values.iter().map(|v| v.matches(['M', 'L']).count()).sum();
    vm.charge(at, vertices * 4, vertices * 384)?;
    Ok(values.iter().map(|v| parse(v, digits)).collect())
}

pub(super) fn static_path(vm: &mut Vm, at: usize, value: &str) -> Result<String> {
    let digits = vm.options.projection_digits;
    if let Some(paths) = read(vm, at, &[value.into()], digits)? {
        Ok(encode(&[&paths[0]], digits).remove(0))
    } else {
        Ok(value.into())
    }
}

pub(crate) struct Encoded {
    pub values: Vec<String>,
    pub times: Option<Vec<String>>,
    pub discrete: bool,
}

impl Encoded {
    pub(crate) fn cost(&self) -> usize {
        let series = |v: &[String]| v.iter().map(String::len).sum::<usize>() + v.len() - 1;
        series(&self.values)
            + self
                .times
                .as_ref()
                .map_or(0, |t| r#" keyTimes="""#.len() + series(t))
            + if self.discrete {
                r#" calcMode="discrete""#.len()
            } else {
                0
            }
    }
}

pub(super) fn holds(values: &[String], times: &[String], discrete: bool) -> Encoded {
    let keep: Vec<_> = (0..values.len())
        .filter(|&i| {
            i == 0
                || i == values.len() - 1
                || values[i] != values[i - 1]
                || !discrete && values[i] != values[i + 1]
        })
        .collect();
    Encoded {
        values: keep.iter().map(|&i| values[i].clone()).collect(),
        times: Some(keep.iter().map(|&i| times[i].clone()).collect()),
        discrete,
    }
}

// Projected mesh channels can switch contours independently as other parts
// uncover them. Keep a reference contour per run, never accumulate offsets.
fn translation(base: &Path, pose: &Path, tolerance: f64) -> Option<[i128; 2]> {
    if base.commands != pose.commands || base.points.len() < 2 {
        return None;
    }
    let mut delta = [0; 2];
    for (axis, offset) in delta.iter_mut().enumerate() {
        let mut lo = i128::MAX;
        let mut hi = i128::MIN;
        for (a, b) in base.points.iter().zip(&pose.points) {
            let d = b[axis] - a[axis];
            lo = lo.min(d);
            hi = hi.max(d);
        }
        // At most one rounding unit of variation on either side of the
        // midpoint. Larger changes may be real clipping or deformation.
        if hi.checked_sub(lo)? > 2 {
            return None;
        }
        *offset = lo + (hi - lo) / 2;
    }
    for (a, b) in base.points.iter().zip(&pose.points) {
        let err = |k: usize| (b[k] - a[k] - delta[k]) as f64;
        if err(0).hypot(err(1)) > tolerance {
            return None;
        }
    }
    Some(delta)
}

pub(super) fn discrete_mesh(
    vm: &mut Vm,
    at: usize,
    clock: &Clock,
    values: &[String],
) -> Result<(Option<Encoded>, Option<Encoded>)> {
    let digits = vm.options.projection_digits;
    vm.charge(
        at,
        values.len(),
        values.len() * 384 + values.iter().map(String::len).sum::<usize>() * 3,
    )?;
    let times: Vec<_> = (0..values.len()).map(|i| clock.stamp(i)).collect();
    let held = holds(values, &times, true);
    let times = held.times.as_ref().unwrap();
    let Some(paths) = read(vm, at, &held.values, digits)? else {
        return Ok((Some(held), None));
    };
    let tolerance = vm.options.visual_error.unwrap_or(0.15) * 10f64.powi(digits as i32);
    let mut plain = Vec::new();
    let mut contours = Vec::new();
    let mut offsets = Vec::new();
    let mut base = 0;
    for (i, path) in paths.iter().enumerate() {
        plain.push(encode(&[path], digits).remove(0));
        // Preserve exact loop closure, even at coarse projection precision.
        if i + 1 == paths.len() && held.values[i] == held.values[0] {
            base = 0;
        }
        let [x, y] = translation(&paths[base], path, tolerance).unwrap_or_else(|| {
            base = i;
            [0, 0]
        });
        contours.push(plain[base].clone());
        offsets.push(format!("{} {}", number(x, digits), number(y, digits)));
    }
    let original = Encoded {
        values: plain,
        times: Some(times.clone()),
        discrete: true,
    };
    let shapes = holds(&contours, times, true);
    let moves = holds(&offsets, times, true);
    let fixed = shapes.values.iter().all(|s| s == &shapes.values[0]);
    // Allow for the longer element name and type, plus a second SMIL
    // element with its own clock when the contour is not constant.
    let overhead = 128
        + clock
            .attributes(true)
            .iter()
            .map(|(k, v)| k.len() + v.len() + 4)
            .sum::<usize>();
    let cost = moves.cost() + if fixed { 32 } else { shapes.cost() + overhead };
    let (geometry, motion) = if cost < original.cost() && moves.values.iter().any(|v| v != "0 0") {
        ((!fixed).then_some(shapes), Some(moves))
    } else {
        (Some(original), None)
    };
    *vm.svg_stats.entry("tracks".into()).or_default() += 1;
    *vm.svg_stats.entry("input_keys".into()).or_default() += values.len();
    *vm.svg_stats.entry("output_keys".into()).or_default() += geometry
        .iter()
        .chain(&motion)
        .map(|s| s.values.len())
        .sum::<usize>();
    Ok((geometry, motion))
}

pub(super) type Offset = [i128; 2];

pub(super) fn offset_track(
    offsets: &[Offset],
    stamps: &[String],
    digits: usize,
    linear: bool,
) -> Encoded {
    let values = offsets
        .iter()
        .map(|&[x, y]| format!("{} {}", number(x, digits), number(y, digits)))
        .collect::<Vec<_>>();
    holds(&values, stamps, !linear)
}

pub(super) enum LocalContour {
    Unsupported,
    Fixed,
    Changing(Encoded),
}

// Rebase the actual visible contour, not the uncut source mesh. The local
// path can change on discrete visibility switches, but a linear track must
// remain rigid so its existing interpolation is preserved.
pub(super) fn local_contours(
    vm: &mut Vm,
    at: usize,
    poses: &[Option<super::Payload>],
    offsets: &[Offset],
    stamps: &[String],
    linear: bool,
) -> Result<LocalContour> {
    let digits = vm.options.projection_digits;
    let tolerance = (vm.options.visual_error.unwrap_or(0.15) * 10f64.powi(digits as i32))
        .min(std::f64::consts::SQRT_2);
    let mut base: Option<Path> = None;
    let mut values = Vec::new();
    let mut times = Vec::new();
    for (i, pose) in poses.iter().enumerate() {
        let data = match pose {
            Some(super::Payload::Path(d)) => d.as_str(),
            None if !linear => "M0 0",
            _ => return Ok(LocalContour::Unsupported),
        };
        vm.charge(at, 1 + data.len() / 4, data.len() * 4)?;
        let Some(mut path) = parse(data, digits) else {
            return Ok(LocalContour::Unsupported);
        };
        if pose.is_some() {
            for p in &mut path.points {
                for k in 0..2 {
                    p[k] -= offsets[i][k];
                    if p[k].unsigned_abs() >= 1 << 126 {
                        return Ok(LocalContour::Unsupported);
                    }
                }
            }
        }
        let closing = i + 1 == poses.len() && pose == &poses[0] && offsets[i] == [0, 0];
        let same = base.as_ref().is_some_and(|b| {
            b.commands == path.commands
                && b.points.iter().zip(&path.points).all(|(a, p)| {
                    let dx = (a[0] - p[0]) as f64;
                    let dy = (a[1] - p[1]) as f64;
                    dx.hypot(dy) <= if closing { 0. } else { tolerance }
                })
        });
        if !same {
            if linear && i > 0 {
                return Ok(LocalContour::Unsupported);
            }
            vm.charge(at, path.points.len() * 4, path.points.len() * 384)?;
            values.push(encode(&[&path], digits).remove(0));
            times.push(stamps[i].clone());
            base = Some(path);
        }
    }
    if values.len() == 1 {
        return Ok(LocalContour::Fixed);
    }
    if times.last() != stamps.last() {
        times.push(stamps.last().unwrap().clone());
        values.push(values.last().unwrap().clone());
    }
    Ok(LocalContour::Changing(Encoded {
        values,
        times: Some(times),
        discrete: true,
    }))
}

// Time-based Ramer-Douglas-Peucker fitting. Bound the error of every vertex,
// so a small centroid displacement cannot hide a large rotation.
fn fit(vm: &mut Vm, at: usize, points: &[Vec<[f64; 2]>], tolerance: f64) -> Result<Vec<usize>> {
    let mut keep = vec![0];
    let mut stack = vec![(0, points.len() - 1)];
    while let Some((left, right)) = stack.pop() {
        if left == right {
            continue;
        }
        let span = (right - left) as f64;
        let mut worst = (tolerance * span).powi(2);
        let mut split = None;
        let a = &points[left];
        let b = &points[right];
        vm.charge(at, 1 + (right - left - 1) * a.len() * 2, 0)?;
        for (i, pose) in points.iter().enumerate().take(right).skip(left + 1) {
            let w = (i - left) as f64;
            for ((start, end), p) in a.iter().zip(b).zip(pose) {
                let d = |j: usize| (p[j] - start[j]) * span - (end[j] - start[j]) * w;
                let (dx, dy) = (d(0), d(1));
                let error = dx * dx + dy * dy;
                if error > worst {
                    worst = error;
                    split = Some(i);
                }
            }
        }
        if let Some(mut i) = split {
            if (i - left).min(right - i) * 16 < right - left {
                i = (left + right) / 2;
            }
            stack.extend([(i, right), (left, i)]);
        } else {
            keep.push(right);
        }
    }
    Ok(keep)
}

fn optimize_impl(
    vm: &mut Vm,
    at: usize,
    attr: &str,
    clock: &Clock,
    mut values: Vec<String>,
    linear: bool,
    authored: Option<Vec<Path>>,
) -> Result<Encoded> {
    let n = values.len() - 1;
    let explicit = !clock.times.is_empty();
    let digits = if authored.is_some() {
        6
    } else {
        vm.options.projection_digits
    };
    vm.charge(at, n, (n + 1) * 128)?;
    let mut times: Vec<_> = (0..=n)
        .map(|i| {
            if explicit {
                clock.stamp(i)
            } else if i == 0 {
                "0".into()
            } else {
                let t = i as f64 / n as f64;
                let text = if linear { decimal(t) } else { fmt(t, 6) };
                text.strip_prefix('0').unwrap_or(&text).to_string()
            }
        })
        .collect();
    if explicit && clock.aligned_uniform && !linear && clock.times.windows(2).all(|w| w[0] < w[1]) {
        let held = holds(&values, &times, true);
        values = held.values;
        times = held.times.unwrap();
    }
    let mut encoded = values.clone();
    let mut paths = None;
    if attr == "d" && linear && explicit {
        // Equal-time cuts separate independent command runs.
        let mut start = 0;
        for stop in 1..=values.len() {
            if stop == values.len() || times[stop - 1] == times[stop] {
                if let Some(run) = read(vm, at, &values[start..stop], digits)? {
                    if run.iter().all(|p| p.commands == run[0].commands) {
                        let compiled = encode(&run.iter().collect::<Vec<_>>(), digits);
                        encoded[start..stop].clone_from_slice(&compiled);
                    }
                }
                start = stop;
            }
        }
    } else if attr == "d" {
        paths = match authored {
            Some(paths) => Some(paths),
            None => read(vm, at, &values, digits)?,
        }
        .filter(|ps| !linear || ps.iter().all(|p| p.commands == ps[0].commands));
        if let Some(ps) = &paths {
            encoded = if linear {
                encode(&ps.iter().collect::<Vec<_>>(), digits)
            } else {
                ps.iter().map(|p| encode(&[p], digits).remove(0)).collect()
            };
        }
    }
    let mut best = Encoded {
        values: encoded,
        times: (explicit || !linear).then(|| times.clone()),
        discrete: !linear,
    };
    if !explicit && best.values.windows(2).any(|w| w[0] == w[1]) {
        let held = holds(&best.values, &times, !linear);
        if held.cost() < best.cost() {
            best = held
        }
    }
    if vm.options.optimization == 2 && linear && !explicit {
        let tolerance = vm.options.visual_error.unwrap_or(0.15);
        let mut candidate = None;
        if let Some(ps) = &paths {
            let points: Vec<Vec<_>> = ps
                .iter()
                .map(|p| p.points.iter().map(|q| q.map(|x| x as f64)).collect())
                .collect();
            let keep = fit(vm, at, &points, tolerance * 10f64.powi(digits as i32))?;
            let shapes = encode(&keep.iter().map(|&i| &ps[i]).collect::<Vec<_>>(), digits);
            candidate = Some((keep, shapes));
        } else if matches!(attr, "x" | "y" | "cx" | "cy") {
            let points: Vec<_> = values
                .iter()
                .map(|x| vec![[x.parse().unwrap_or(f64::NAN), 0.]])
                .collect();
            let keep = fit(vm, at, &points, tolerance / std::f64::consts::SQRT_2)?;
            let samples = keep.iter().map(|&i| values[i].clone()).collect();
            candidate = Some((keep, samples));
        }
        if let Some((keep, samples)) = candidate {
            let reduced = Encoded {
                values: samples,
                times: Some(keep.into_iter().map(|i| times[i].clone()).collect()),
                discrete: false,
            };
            if reduced.cost() < best.cost() {
                best = reduced;
                *vm.svg_stats.entry("fitted_tracks".into()).or_default() += 1;
            }
        }
    }
    *vm.svg_stats.entry("tracks".into()).or_default() += 1;
    *vm.svg_stats.entry("input_keys".into()).or_default() += n + 1;
    *vm.svg_stats.entry("output_keys".into()).or_default() += best.values.len();
    Ok(best)
}

pub(super) fn optimize(
    vm: &mut Vm,
    at: usize,
    attr: &str,
    clock: &Clock,
    values: Vec<String>,
    linear: bool,
) -> Result<Encoded> {
    optimize_impl(vm, at, attr, clock, values, linear, None)
}

// Authored paths may omit a lineto command. Accept only bounded decimals and
// absolute M/L/Z paths. Any other grammar is preserved byte-for-byte.
fn authored_path(mut input: &str) -> Option<Path> {
    fn separator(s: &str) -> Option<&str> {
        if s.starts_with(' ') {
            Some(s.trim_start_matches(' '))
        } else if let Some(rest) = s.strip_prefix(',') {
            Some(rest.strip_prefix(' ').unwrap_or(rest))
        } else {
            s.starts_with('-').then_some(s)
        }
    }
    fn token(s: &str) -> Option<(i128, &str)> {
        let body = s.strip_prefix('-').unwrap_or(s);
        let whole = body.bytes().take_while(u8::is_ascii_digit).count();
        if whole > 12 {
            return None;
        }
        let mut rest = &body[whole..];
        if let Some(after) = rest.strip_prefix('.') {
            let frac = after.bytes().take_while(u8::is_ascii_digit).count();
            if !(1..=6).contains(&frac) {
                return None;
            }
            rest = &after[frac..];
        } else if whole == 0 {
            return None;
        }
        Some((coordinate(&s[..s.len() - rest.len()], 6)?, rest))
    }
    let mut commands = Vec::new();
    let mut points = Vec::new();
    while !input.is_empty() {
        let rest = input.trim_start_matches(' ');
        let cmd = match rest.as_bytes().first()? {
            &op @ (b'M' | b'L' | b'Z') => {
                input = &rest[1..];
                if op != b'Z' {
                    input = input.trim_start_matches(' ');
                }
                op
            }
            _ => {
                input = separator(input)?;
                b'L'
            }
        };
        if (commands.is_empty() || commands.last() == Some(&b'Z')) && cmd != b'M' {
            return None;
        }
        commands.push(cmd);
        if cmd == b'Z' {
            continue;
        }
        let (x, rest) = token(input)?;
        let (y, rest) = token(separator(rest)?)?;
        points.push([x, y]);
        input = rest;
    }
    (!commands.is_empty()).then_some(Path { commands, points })
}

fn authored_read(vm: &mut Vm, at: usize, values: &[&str]) -> Result<Option<Vec<Path>>> {
    let size: usize = values.iter().map(|v| v.len()).sum();
    vm.charge(at, values.len() + size / 8, values.len() * 96 + size * 4)?;
    if values.iter().any(|s| s.contains('A')) {
        return Ok(None);
    }
    vm.charge(at, size / 3 * 4, size / 3 * 384)?;
    Ok(values.iter().map(|v| authored_path(v)).collect())
}

pub(crate) fn authored_static(vm: &mut Vm, at: usize, data: &str) -> Result<Option<String>> {
    Ok(authored_read(vm, at, &[data])?.map(|p| encode(&[&p[0]], 6).remove(0)))
}

pub(crate) fn authored_track(vm: &mut Vm, at: usize, data: &str) -> Result<Option<Encoded>> {
    let samples: Vec<_> = data.split(';').collect();
    let Some(paths) = authored_read(vm, at, &samples)? else {
        return Ok(None);
    };
    if paths.iter().any(|p| p.commands != paths[0].commands) {
        return Ok(None);
    }
    let values = samples.into_iter().map(String::from).collect();
    let clock = Clock {
        samples: paths.len() - 1,
        ..Default::default()
    };
    let track = optimize_impl(vm, at, "d", &clock, values, true, Some(paths))?;
    Ok(Some(track))
}

#[cfg(test)]
mod playback {
    use super::*;
    use crate::Options;
    #[test]
    fn shared_motion_rebases_clipped_paths_and_preserves_switch_times() {
        use crate::render::Payload;
        let mut vm = Vm::new(Options {
            optimization: 2,
            projection_digits: 2,
            ..Default::default()
        });
        let poses = [
            Some("M0 0L3 0L3 2Z"),
            Some("M1 1L4 1L4 3Z"),
            Some("M2 2L4 2L4 4Z"),
            None,
            None,
            Some("M0 0L3 0L3 2Z"),
        ]
        .map(|d| d.map(|s| Payload::Path(s.into())));
        let motion = [0, 100, 200, 300, 400, 0].map(|n| [n, n]);
        let times = ["0", ".1", ".3", ".5", ".8", "1"].map(String::from);
        let LocalContour::Changing(path) =
            local_contours(&mut vm, 0, &poses, &motion, &times, false).unwrap()
        else {
            panic!("expected discrete visibility switches");
        };
        assert_eq!(path.times.unwrap(), ["0", ".3", ".5", "1"]);
        assert_eq!(
            path.values[1],
            static_path(&mut vm, 0, "M0 0L2 0L2 2Z").unwrap()
        );
        assert_eq!(path.values[2], "M0 0");
        assert_eq!(path.values[3], path.values[0]);
        assert!(matches!(
            local_contours(&mut vm, 0, &poses, &motion, &times, true).unwrap(),
            LocalContour::Unsupported
        ));
    }

    #[test]
    fn shared_motion_obeys_visual_error_and_checks_against_the_reference_pose() {
        use crate::render::Payload;
        let mut vm = Vm::new(Options {
            optimization: 2,
            projection_digits: 2,
            ..Default::default()
        });
        let poses =
            ["M0 0L1 1", "M1 1L2.01 2.01", "M2 2L3.02 3.02"].map(|d| Some(Payload::Path(d.into())));
        let offsets = [[0, 0], [100, 100], [200, 200]];
        let stamps = ["0", ".5", "1"].map(String::from);
        let mut local = |n, error| {
            vm.options.visual_error = Some(error);
            local_contours(&mut vm, 0, &poses[..n], &offsets[..n], &stamps[..n], true).unwrap()
        };
        assert!(matches!(local(2, 0.015), LocalContour::Fixed));
        assert!(matches!(local(2, 0.01), LocalContour::Unsupported));
        assert!(matches!(local(3, 0.015), LocalContour::Unsupported));
    }

    #[test]
    fn projected_translation_checks_each_vertex_and_command() {
        let base = parse("M0 0L1 0L1 1Z", 2).unwrap();
        let rounded = parse("M3 2L4.01 2L4 3.01Z", 2).unwrap();
        assert_eq!(translation(&base, &rounded, 1.0), Some([300, 200]));
        assert_eq!(translation(&base, &rounded, 0.9), None);
        let diagonal = parse("M3 2L4.01 2.01L4 3Z", 2).unwrap();
        assert_eq!(translation(&base, &diagonal, 1.0), None);
        for changed in ["M3 2L4.03 2L4 3Z", "M3 2M4 2L4 3Z", "M0 0"] {
            assert_eq!(translation(&base, &parse(changed, 2).unwrap(), 100.), None);
        }
    }

    #[test]
    fn discrete_mesh_reuses_contours_between_visibility_changes() {
        let mut vm = Vm::new(Options {
            optimization: 2,
            projection_digits: 2,
            ..Default::default()
        });
        let mut values = Vec::new();
        for i in 0..=32 {
            let x = 100 + i;
            values.push(format!(
                "M{x} 100L{} 120L{} 140L{} 115L{} 72Z",
                x + 30,
                x + 26,
                x - 17,
                x - 25
            ));
        }
        let mut clock = Clock {
            samples: 32,
            times: (0..=32).map(|i| (i * i) as f64 / 1024.).collect(),
            ..Default::default()
        };
        values[32] = values[0].clone();
        let (path, moves) = discrete_mesh(&mut vm, 0, &clock, &values).unwrap();
        assert!(path.is_none());
        let moves = moves.unwrap();
        assert_eq!(moves.values[31], "31 0");
        assert_eq!(moves.values[32], "0 0");
        assert_eq!(moves.times.unwrap()[17], clock.stamp(17));
        values[15..18].fill("M0 0".into());
        let (path, moves) = discrete_mesh(&mut vm, 0, &clock, &values).unwrap();
        let path = path.unwrap();
        assert_eq!(path.values[1], "M0 0");
        assert_eq!(path.times.unwrap(), [0, 15, 18, 32].map(|i| clock.stamp(i)));
        let moves = moves.unwrap();
        let times = moves.times.unwrap();
        assert_eq!(
            moves.values[times.iter().position(|t| t == &clock.stamp(15)).unwrap()],
            "0 0"
        );
        assert!(!times.contains(&clock.stamp(16)));
        // Keep a short track as a plain path when SMIL overhead dominates.
        clock.samples = 1;
        clock.times.clear();
        assert!(
            discrete_mesh(&mut vm, 0, &clock, &["M0 0L1 1".into(), "M1 0L2 1".into()])
                .unwrap()
                .1
                .is_none()
        );
    }

    #[test]
    fn linear_plateaus_and_discrete_holds_preserve_final_sample() {
        let mut vm = Vm::new(Options {
            optimization: 1,
            ..Default::default()
        });
        let values = [
            vec!["none".into(); 10],
            vec!["inline".into(); 8],
            vec!["none".into()],
        ]
        .concat();
        let t = optimize(
            &mut vm,
            0,
            "display",
            &Clock {
                samples: 18,
                ..Default::default()
            },
            values,
            false,
        )
        .unwrap();
        assert!(t.discrete);
        assert_eq!(t.values, ["none", "inline", "none"]);
        assert_eq!(t.times.unwrap(), ["0", ".555556", "1"]);
        let values = [
            vec!["M100 400L105 410".into(); 9],
            vec!["M110 420L120 430".into(); 8],
        ]
        .concat();
        let t = optimize(
            &mut vm,
            0,
            "d",
            &Clock {
                samples: 16,
                ..Default::default()
            },
            values,
            true,
        )
        .unwrap();
        assert!(!t.discrete);
        assert_eq!(t.times.unwrap(), ["0", ".5", ".5625", "1"]);
        assert_eq!(t.values.last().unwrap(), "M110 420l10 10");
    }

    #[test]
    fn only_generated_discrete_clocks_can_drop_aligned_holds() {
        let grid = (0..=6).map(|i| i as f64 / 6.).collect::<Vec<_>>();
        let uniform = Clock {
            samples: 6,
            repeat: "indefinite".into(),
            duration: "4s".into(),
            ..Default::default()
        };
        let clock = uniform.aligned(grid.clone());
        assert_ne!(clock.time(5), grid[5]);
        let values = vec!["M0 0", "M0 0", "M0 0", "M2 2", "M2 2", "M0 0", "M0 0"]
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>();
        for level in [1, 2] {
            let mut vm = Vm::new(Options {
                optimization: level,
                ..Default::default()
            });
            let mut build =
                |c: &Clock, linear| optimize(&mut vm, 0, "d", c, values.clone(), linear).unwrap();
            let compact = build(&clock, false);
            assert!(compact.discrete);
            assert_eq!(compact.times.unwrap(), [0, 3, 5, 6].map(|i| clock.stamp(i)));
            assert_eq!(compact.values, ["M0 0", "M2 2", "M0 0", "M0 0"]);
            assert_eq!(build(&clock, true).times.unwrap().len(), 7);
            for times in [clock.times.clone(), vec![0., 0.1, 0.1, 0.5, 0.6, 0.9, 1.]] {
                let explicit = Clock {
                    times,
                    ..uniform.clone()
                };
                assert_eq!(build(&explicit, false).values, values);
            }
            let extra = uniform.aligned(vec![0., 0.15, 0.2, 0.5, 0.7, 0.9, 1.]);
            assert_eq!(build(&extra, false).values, values);
        }
    }
}
