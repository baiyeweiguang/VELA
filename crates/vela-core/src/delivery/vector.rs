//! Lower provable numeric tracks to SVG. A match is a statement about the
//! expression for *all* times. A separate, bounded sampling pass handles
//! remaining documents. Never present those samples as exact trajectories.
mod sampled;
use crate::time::seconds;
use crate::{
    builtins::decimal,
    ir::{
        walk::{self, Item},
        Expr, ExprKind as E, Field, Op, StmtKind as S,
    },
    Error, Node, Result,
};
use num_traits::ToPrimitive;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
struct Tracks {
    fields: HashMap<usize, Track>,
    blocked: Option<(usize, usize)>,
}
#[derive(Clone)]
struct Track {
    times: Vec<f64>,
    values: Vec<f64>,
    transform: bool,
    discrete: bool,
    spline: Option<[f64; 4]>,
}

fn inner(mut e: &Expr) -> &Expr {
    while let E::Group(x) = &e.kind {
        e = x
    }
    e
}
fn id(e: &Expr) -> Option<&str> {
    if let E::Id(name) = &inner(e).kind {
        Some(name)
    } else {
        None
    }
}
fn number(e: &Expr) -> Option<f64> {
    match &inner(e).kind {
        E::Num(v) => Some(*v),
        E::Unary(Op::Sub, v) => number(v).map(|n| -n),
        _ => None,
    }
}
// Accept a single scaled clock and at most one offset. Reassociating
// nested additions can erase observable rounding (e.g. 1e16+time-1e16).
fn scaled(e: &Expr, end: f64) -> Option<f64> {
    if id(e) == Some("time") {
        return Some(end);
    }
    let E::Binary(op, x, y) = &inner(e).kind else {
        return None;
    };
    match op {
        Op::Mul if id(x) == Some("time") => Some(end * number(y)?),
        Op::Mul if id(y) == Some("time") => Some(number(x)? * end),
        Op::Div if id(x) == Some("time") => Some(end / number(y)?),
        _ => None,
    }
}

fn endpoints(e: &Expr, end: f64) -> Option<[f64; 2]> {
    if let Some(v) = scaled(e, end) {
        return Some([0., v]);
    }
    let E::Binary(op, x, y) = &inner(e).kind else {
        return None;
    };
    if let Some(n) = number(x) {
        let v = scaled(y, end)?;
        match op {
            Op::Add => Some([n, n + v]),
            Op::Sub => Some([n, n - v]),
            _ => None,
        }
    } else {
        let n = number(y)?;
        let v = scaled(x, end)?;
        match op {
            Op::Add => Some([n, v + n]),
            Op::Sub => Some([-n, v - n]),
            _ => None,
        }
    }
}

fn track(expr: &Expr, duration: Option<f64>) -> Option<Track> {
    let e = inner(expr);
    let mut out = Track {
        times: vec![],
        values: vec![],
        transform: false,
        discrete: false,
        spline: None,
    };
    if let E::Call(f, args, false) = &e.kind {
        match (id(f)?, &args[..]) {
            ("rotate", [x]) => {
                let mut t = track(x, duration)?;
                if t.transform {
                    return None;
                }
                t.transform = true;
                return Some(t);
            }
            ("keyframes", [clock, keys, rest @ ..]) if id(clock) == Some("time") => {
                if let [opts] = rest {
                    let E::Object(pairs) = &inner(opts).kind else {
                        return None;
                    };
                    for (k, v) in pairs {
                        let E::Str(k) = &k.as_ref()?.kind else {
                            return None;
                        };
                        match (k.as_ref(), &v.kind) {
                            ("mode", E::Str(v)) => out.discrete = v.as_ref() == "discrete",
                            ("easing", E::Str(v)) if v.as_ref() == "linear" => out.spline = None,
                            ("easing", E::Str(v)) => {
                                out.spline = Some(vela_stdlib::motion::easing_curve(v)?)
                            }
                            ("easing", E::Array(items)) if items.len() == 4 => {
                                let [a, b, c, d] = &items[..] else {
                                    return None;
                                };
                                let controls = [number(a)?, number(b)?, number(c)?, number(d)?];
                                if !controls.iter().all(|v| (0.0..=1.0).contains(v)) {
                                    return None;
                                }
                                out.spline = Some(controls);
                            }
                            _ => return None,
                        }
                    }
                } else if !rest.is_empty() {
                    return None;
                }
                let E::Array(rows) = &inner(keys).kind else {
                    return None;
                };
                for row in rows {
                    let E::Array(pair) = &inner(row).kind else {
                        return None;
                    };
                    let [t, v] = &pair[..] else { return None };
                    let (t, v) = (number(t)?, number(v)?);
                    if !t.is_finite()
                        || !v.is_finite()
                        || t < 0.
                        || out.times.last().is_some_and(|prev| t <= *prev)
                    {
                        return None;
                    }
                    out.times.push(t);
                    out.values.push(v);
                }
                if out.times.len() < 2 {
                    return None;
                }
                return Some(out);
            }
            _ => return None,
        }
    }
    let end = duration?;
    let [a, b] = endpoints(e, end)?;
    if a == b || !a.is_finite() || !b.is_finite() {
        return None;
    }
    out.times = vec![0., end];
    out.values = vec![a, b];
    Some(out)
}

fn approve(expr: &Expr, allowed: &mut HashSet<usize>) {
    walk::walk(vec![Item::E(expr)], |item| {
        if let Item::E(e) = item {
            allowed.insert(e.at);
        }
        true
    });
}

fn analyze(
    graph: &crate::modules::Graph,
    duration: Option<f64>,
    binding: &crate::runtime::binding_state::BindingState,
) -> Tracks {
    let mut out = Tracks {
        blocked: binding.facts.motion_shadow,
        ..Default::default()
    };
    for (file, module) in graph.units.iter().enumerate() {
        let unit = &module.program;
        let mut constants = HashMap::new();
        let mut reads = vec![];
        let mut fields = vec![];
        let mut allowed = HashSet::new();
        let mut stack = vec![];
        walk::block(&mut stack, &unit.block);
        walk::walk(stack, |item| {
            match item {
                Item::S(stmt) => match &stmt.kind {
                    S::Declare {
                        mutable: false,
                        bindings,
                    } if file == 0 => {
                        for (p, v) in bindings {
                            if let (Some(name), Some(e)) = (id(p), v) {
                                if !binding.deps(file, e.at).time() {
                                    continue;
                                }
                                if let Some(t) = track(e, duration) {
                                    if constants.insert(name, t).is_some() {
                                        out.blocked = Some((file, p.at))
                                    }
                                    approve(e, &mut allowed);
                                }
                            }
                        }
                    }
                    S::Element(_, attrs, _) if file == 0 => {
                        for field in attrs {
                            if let Field::Arg(e) | Field::Named(_, _, e) = field {
                                fields.push(e)
                            }
                        }
                    }
                    S::Setting(d, attrs, _) if d.event() => {
                        // The event schedule is fixed by staging. A literal wave
                        // callback has its own absolute sample clock.
                        for field in attrs {
                            if let Field::Arg(e) = field {
                                if matches!(inner(e).kind, E::Lambda(..)) {
                                    approve(e, &mut allowed)
                                }
                            }
                        }
                    }
                    _ => {}
                },
                Item::E(e) => {
                    if let E::Id(name) = &e.kind {
                        reads.push((name.as_str(), e.at))
                    }
                }
            }
            true
        });
        for field in fields {
            if !binding.deps(file, field.at).time() {
                continue;
            }
            if let Some(t) = id(field)
                .and_then(|s| constants.get(s))
                .cloned()
                .or_else(|| track(field, duration))
            {
                approve(field, &mut allowed);
                out.fields.insert(field.at, t);
            }
        }
        for (name, at) in reads {
            let deps = binding.deps(file, at);
            let clock = name == "time" && (!deps.sample_time() || deps.time());
            if (clock || constants.contains_key(name) && deps.time()) && !allowed.contains(&at) {
                out.blocked = Some((file, at));
                return out;
            }
        }
    }
    out
}

fn unsupported(file: usize, at: usize) -> Error {
    let mut err = Error::new(
        at,
        "E_EXPORT_UNSUPPORTED",
        "This motion cannot be represented exactly in SVG. Use --start for a snapshot or export MP4 for playback.",
    );
    err.file = Some(file);
    err
}

impl Tracks {
    fn install(&self, nodes: &mut [Node], vm: &mut crate::Execution, repeat: bool) -> Result<()> {
        if let Some((file, at)) = self.blocked {
            return Err(unsupported(file, at));
        }
        let mut pending: Vec<_> = nodes.iter_mut().collect();
        let mut found = HashSet::new();
        let mut changes = vec![];
        let mut index = 0;
        while let Some(node) = pending.pop() {
            if node.file == 0 {
                for (attr, origin) in &node.fields {
                    let Some(curve) = self.fields.get(&origin.value) else {
                        continue;
                    };
                    if origin.overrides != 0
                        || node.generated_order().is_some()
                        || node.attrs.contains_key("style")
                        || !(if curve.transform {
                            attr == "transform"
                        } else {
                            matches!(
                                attr.as_str(),
                                "x" | "y"
                                    | "x1"
                                    | "x2"
                                    | "y1"
                                    | "y2"
                                    | "cx"
                                    | "cy"
                                    | "r"
                                    | "rx"
                                    | "ry"
                                    | "width"
                                    | "height"
                                    | "opacity"
                                    | "fill-opacity"
                                    | "stroke-opacity"
                                    | "stroke-width"
                                    | "stroke-dashoffset"
                            )
                        })
                    {
                        return Err(unsupported(0, origin.value));
                    }
                    let count = vm.budget.node_count + changes.len() + 1;
                    if count > vm.budget.limits.nodes {
                        return Err(vm.budget.exceeded(origin.value, "nodes", count));
                    }
                    let start = curve.times[0];
                    if repeat && (start != 0. || curve.times.last().copied() != vm.duration) {
                        return Err(unsupported(0, origin.value));
                    }
                    let begin = seconds(start);
                    let span = seconds(*curve.times.last().unwrap()) - &begin;
                    let ratio =
                        |t: &f64| decimal(((seconds(*t) - &begin) / &span).to_f64().unwrap());
                    if attr != "transform"
                        && node.attrs.get(attr).and_then(|v| v.parse::<f64>().ok())
                            != Some(curve.values[0])
                    {
                        return Err(unsupported(0, origin.value));
                    }
                    let mut a = Node::new(
                        if curve.transform {
                            "animateTransform"
                        } else {
                            "animate"
                        },
                        origin.value,
                    );
                    if curve.transform {
                        a.attrs.insert("type".into(), "rotate".into());
                    }
                    if start != 0. {
                        a.attrs
                            .insert("begin".into(), format!("{}s", decimal(start)));
                    }
                    if curve.discrete {
                        a.attrs.insert("calcMode".into(), "discrete".into());
                    }
                    if let Some(points) = curve.spline {
                        let text = points.map(decimal).join(" ");
                        a.attrs.insert("calcMode".into(), "spline".into());
                        a.attrs.insert(
                            "keySplines".into(),
                            vec![text; curve.times.len() - 1].join(";"),
                        );
                    }
                    a.attrs.insert("attributeName".into(), attr.clone());
                    a.attrs.insert(
                        "values".into(),
                        curve
                            .values
                            .iter()
                            .map(|v| decimal(*v))
                            .collect::<Vec<_>>()
                            .join(";"),
                    );
                    a.attrs.insert(
                        "keyTimes".into(),
                        curve.times.iter().map(ratio).collect::<Vec<_>>().join(";"),
                    );
                    a.attrs.insert(
                        "dur".into(),
                        format!("{}s", decimal(span.to_f64().unwrap())),
                    );
                    finish(&mut a, repeat);
                    let mut bytes = std::mem::size_of::<Node>();
                    for (key, value) in &a.attrs {
                        if value.len() > vm.budget.limits.string {
                            return Err(vm.budget.exceeded(origin.value, "string", value.len()));
                        }
                        bytes += key.len() + value.len();
                    }
                    vm.budget.charge(origin.value, curve.times.len(), bytes)?;
                    crate::svg::validation::validate(&a, Some(node), true)?;
                    changes.push((index, a));
                    found.insert(origin.value);
                }
            }
            index += 1;
            pending.extend(node.children.iter_mut());
        }
        if found.is_empty() || found.len() != self.fields.len() {
            return Err(unsupported(
                0,
                self.fields
                    .keys()
                    .copied()
                    .filter(|k| !found.contains(k))
                    .min()
                    .unwrap_or_default(),
            ));
        }
        vm.budget.node_count += changes.len();
        // Publish only after proving the complete document, never a partial track.
        let mut pending: Vec<_> = nodes.iter_mut().collect();
        let mut changes = changes.into_iter().peekable();
        let mut index = 0;
        while let Some(node) = pending.pop() {
            let original = node.children.len();
            while changes.peek().is_some_and(|(key, _)| *key == index) {
                node.children.push(changes.next().unwrap().1);
            }
            index += 1;
            pending.extend(node.children[..original].iter_mut());
        }
        Ok(())
    }
}

fn finish(a: &mut Node, repeat: bool) {
    let (key, value) = if repeat {
        ("repeatCount", "indefinite")
    } else {
        ("fill", "freeze")
    };
    a.attrs.insert(key.into(), value.into());
}

pub(crate) fn install(program: &crate::Program, vm: &mut crate::Execution) -> Result<()> {
    let repeat = program.entry().block.code.iter().any(|s| {
        s.work_duration().is_some() && matches!(&s.kind, S::Setting(_, f, _) if f.len() == 2)
    });
    let tracks = analyze(program.graph(), vm.duration, &vm.binding);
    let mut nodes = std::mem::take(&mut vm.document.nodes);
    let result = tracks.install(&mut nodes, vm, repeat);
    vm.document.nodes = nodes;
    match result {
        Err(e)
            if e.code == "E_EXPORT_UNSUPPORTED"
                && (!vm.options.check
                    || vm.options.baseline.is_some()
                    || vm.has_artifact_claims()) =>
        {
            let Some(duration) = vm.duration else {
                return Err(Error {
                    message: "Sampling SVG motion needs a finite duration! declaration. Use --start for a snapshot or export MP4.".into(),
                    ..e
                });
            };
            sampled::install(program, vm, duration, repeat, e.at)
        }
        other => other,
    }
}
