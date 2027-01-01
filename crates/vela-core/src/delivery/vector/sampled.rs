//! A bounded, approximate SVG delivery of the ordinary two-dimensional
//! document. Only changing fields are retained. A slot is a paint position,
//! not an object ID: crossing silhouettes must never swap their z order.
use super::{decimal, finish, id, inner, number, walk, Item, Op, E};
use crate::{builtins::Matrix, Error, Execution, Node, Program, Result, Target};
use indexmap::IndexMap;
use std::collections::{HashMap, HashSet};
use vela_stdlib::vector::Time;

fn unsupported(at: usize, why: &str) -> Error {
    Error::new(
        at,
        "E_EXPORT_UNSUPPORTED",
        format!("{why}. Use --start for a snapshot or export MP4 for playback."),
    )
}

// Keep literal discontinuities and short keys, including events falling
// entirely between two regular observations.
fn schedule(program: &Program, duration: f64, bytes: usize) -> Result<Vec<f64>> {
    // Bound replay work by both time and initial document size. This is
    // an estimate, the ordinary hard output limit still applies afterwards.
    let cap = (28_000_000 / bytes.max(1)).clamp(2, 480);
    // Prefer whole and half-second boundaries for slower, heavier scenes.
    let rate = (2. * (cap as f64 / (2. * duration)).ceil()).min(30.);
    let count = ((duration * rate).ceil() as usize).clamp(2, 480.min(2 * cap));
    let mut times: Vec<_> = (0..=count).map(|n| n as f64 / count as f64).collect();
    let mut cue = |t: f64| {
        let u = t / duration;
        if (0.0..=1.0).contains(&u) && times.len() <= 1024 {
            for x in [u - 0.000001, u, u + 0.000001] {
                if (0.0..=1.0).contains(&x) {
                    times.push(x);
                }
            }
        }
    };
    for unit in &program.graph().units {
        let mut stack = vec![];
        walk::block(&mut stack, &unit.program.block);
        walk::walk(stack, |item| {
            if let Item::E(e) = item {
                match &e.kind {
                    E::Binary(Op::Lt | Op::Gt | Op::Le | Op::Ge | Op::Eq | Op::Ne, x, y) => {
                        for (a, b) in [(x, y), (y, x)] {
                            if id(a) == Some("time") {
                                if let Some(t) = number(b) {
                                    cue(t);
                                }
                            }
                        }
                    }
                    E::Call(f, args, false) if id(f) == Some("timeline") => {
                        if let [clock, opts] = &args[..] {
                            if id(clock) == Some("time") {
                                if let E::Object(pairs) = &inner(opts).kind {
                                    let get = |name: &str| {
                                        pairs.iter().find_map(|(k, v)| match &k.as_ref()?.kind {
                                            E::Str(key) if key.as_ref() == name => number(v),
                                            _ => None,
                                        })
                                    };
                                    let start = get("begin").unwrap_or(0.);
                                    if start > 0. {
                                        cue(start);
                                    }
                                    if let Some(d) = get("duration") {
                                        if d > 0. && start + d < duration {
                                            cue(start + d);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    E::Call(f, args, false) if id(f) == Some("keyframes") => {
                        if let [clock, keys, ..] = &args[..] {
                            let E::Array(rows) = &inner(keys).kind else {
                                return true;
                            };
                            let stamp = |e: &crate::ir::Expr| match &inner(e).kind {
                                E::Array(pair) => pair.first().and_then(number),
                                _ => None,
                            };
                            if id(clock) == Some("time") {
                                for t in rows.iter().filter_map(stamp) {
                                    cue(t);
                                }
                            } else if rows.last().and_then(stamp) == Some(1.) {
                                // A common local clock is progress through the
                                // work. Probe its literal knots as well as the
                                // regular grid. Sampling still runs the source.
                                for t in rows.iter().filter_map(stamp) {
                                    let index = t * count as f64;
                                    if (index - index.round()).abs() > 1e-8 {
                                        cue(t * duration);
                                    }
                                }
                            }
                        }
                    }
                    _ => (),
                }
            }
            true
        });
    }
    if times.len() > 1024 || !(1e-9..=9e9).contains(&duration) {
        return Err(unsupported(
            0,
            "SVG sampling exceeds the clock or event range",
        ));
    }
    times.sort_by(f64::total_cmp);
    times.dedup_by(|a, b| *a as f32 == *b as f32);
    Ok(times)
}

struct Slot {
    node: Node,
    children: Vec<Slot>,
    changes: IndexMap<String, Keys>,
    // Times of toggles, starting from visible.
    toggles: Vec<usize>,
}
type Keys = Vec<(usize, String)>;

// Keep a producer's segment as one path (one clock, not four) even if
// it later splits into multiple visible pieces. Leave authored lines alone.
fn normalize(nodes: &mut [Node]) {
    for n in nodes {
        let fields = ["x1", "y1", "x2", "y2"];
        if n.series.is_some()
            && n.name == "line"
            && !n.attrs.contains_key("id")
            && fields.iter().all(|k| n.attrs.contains_key(*k))
        {
            let [x, y, u, v] = fields.map(|k| n.attrs.shift_remove(k).unwrap());
            n.attrs.insert("d".into(), format!("M{x} {y}L{u} {v}"));
            n.name = "path".into();
        }
        normalize(&mut n.children);
    }
}

// A later branch is serialized into the initial DOM even while hidden.
// Never hoist active content, links to other documents or event handlers.
fn inert(node: &Node) -> bool {
    (!node.is_element() && matches!(node.name.as_str(), "!text" | "!comment")
        || node.namespace == crate::svg::SVG
            && !matches!(
                node.local(),
                "script" | "style" | "foreignObject" | "image" | "a" | "set" | "iframe" | "handler"
            )
            && node.attrs.iter().all(|(k, v)| {
                !k.to_ascii_lowercase().starts_with("on")
                    && k != "style"
                    && (!node.is_href(k) || v.starts_with('#'))
            }))
        && node.children.iter().all(inert)
}

fn animatable(name: &str) -> bool {
    matches!(
        name,
        "d" | "points"
            | "transform"
            | "x"
            | "y"
            | "x1"
            | "y1"
            | "x2"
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
            | "fill"
            | "stroke"
            | "stop-color"
            | "stop-opacity"
            | "dx"
            | "dy"
            | "scale"
    )
}

// Compare producer polylines on the same six-decimal grid as the emitted
// samples. H and V are encoding choices, not changes in topology.
type Point = [i64; 2];
type Contour = Vec<(char, Point)>;
fn contour(data: &str) -> Option<Contour> {
    use svgtypes::{SimplePathSegment::*, SimplifyingPathParser};
    SimplifyingPathParser::from(data)
        .map(|s| {
            let (op, x, y) = match s.ok()? {
                MoveTo { x, y } => ('M', x, y),
                LineTo { x, y } => ('L', x, y),
                ClosePath => return Some(('Z', [0; 2])),
                _ => return None,
            };
            let point = [x, y].map(|c| (c * 1e6).round());
            point
                .iter()
                .all(|v| v.abs() < 9e15)
                .then(|| (op, point.map(|v| v as i64)))
        })
        .collect()
}

fn encode(poly: &Contour) -> String {
    let mut out = String::new();
    for &(op, [x, y]) in poly {
        out.push(op);
        if op != 'Z' {
            out.push_str(&decimal(x as f64 / 1e6));
            out.push(' ');
            out.push_str(&decimal(y as f64 / 1e6));
        }
    }
    out
}

// Clipping may choose a different starting corner. Changing only M
// preserves the winding and the destination outline.
fn align_ring(left: &Contour, right: &mut Contour, edges: &Motion) -> bool {
    let n = left.len().saturating_sub(1);
    if n < 3 || left[n].0 != 'Z' || left[1..n].iter().any(|p| p.0 != 'L') {
        return false;
    }
    let Some(j) =
        traced_offset(left, right, edges, n).or_else(|| translated_offset(left, right, n))
    else {
        return false;
    };
    right[0].0 = 'L';
    right[..n].rotate_left(j);
    right[0].0 = 'M';
    true
}

fn translated_offset(left: &Contour, right: &Contour, n: usize) -> Option<usize> {
    let sum = |p: &Contour, k: usize| p[..n].iter().map(|v| v.1[k] as i128).sum::<i128>();
    let delta = [0, 1].map(|k| (sum(right, k) - sum(left, k)) / n as i128);
    let matches = |a: Point, b: Point| {
        (0..2).all(|k| (b[k] as i128 - a[k] as i128 - delta[k]).abs() <= 20_000)
    };
    let j = right[..n].iter().position(|p| matches(left[0].1, p.1))?;
    (j != 0 && (0..n).all(|i| matches(left[i].1, right[(i + j) % n].1))).then_some(j)
}

type Motion = HashMap<Point, Option<Point>>;

fn record(motion: &mut Motion, left: &Contour, right: &Contour) {
    for (&(op, x), &(_, y)) in left.iter().zip(right) {
        if op != 'Z' {
            let entry = motion.entry(x).or_insert(Some(y));
            if *entry != Some(y) {
                *entry = None;
            }
        }
    }
}

// A deforming ring need not be a translation. Require independent open
// edges to trace at least half the corners consecutively (at least three).
// Every witness must imply the same cyclic offset, including across M.
fn traced_offset(left: &Contour, right: &Contour, edges: &Motion, n: usize) -> Option<usize> {
    let (i, dest) = left[..n]
        .iter()
        .enumerate()
        .find_map(|(i, p)| edges.get(&p.1).map(|v| (i, *v)))?;
    let dest = dest?;
    let j = right[..n].iter().position(|p| p.1 == dest)?;
    if i == j {
        return None;
    }
    let shift = (n + j - i) % n;
    let mut seen = HashSet::new();
    for ring in [left, right] {
        seen.clear();
        if ring[..n].iter().any(|p| !seen.insert(p.1)) {
            return None;
        }
    }
    let (mut start, mut run, mut best) = (0, 0, 0);
    for (k, &(_, x)) in left[..n].iter().enumerate() {
        if let Some(y) = edges.get(&x) {
            if *y != Some(right[(k + shift) % n].1) {
                return None;
            }
            run += 1;
            best = best.max(run);
        } else {
            if run == k {
                start = run;
            }
            run = 0;
        }
    }
    (best.max(start + run) >= 3.max(n.div_ceil(2))).then_some(shift)
}

// A cut may remove only part of a contour. Keep shared vertices moving
// until the cut when another, compatible sibling establishes their path
// and the destination really occurs on the clipped contour. An ambiguous
// correspondence is not evidence. Never join different coordinate spaces.
fn bridge(slots: &mut [Slot], i: usize, vm: &mut Execution) -> Result<()> {
    let mut motion = Motion::new();
    let mut closed = vec![];
    let mut cuts = vec![];
    for slot in slots {
        if slot.node.series.is_none()
            || slot.node.attrs.contains_key("transform")
            || slot.toggles.last() == Some(&i)
        {
            continue;
        }
        let Some(keys) = slot.changes.get_mut("d") else {
            continue;
        };
        let [.., (_, a), (step, b)] = &keys[..] else {
            continue;
        };
        if *step != i {
            continue;
        }
        let (Some(left), Some(right)) = (contour(a), contour(b)) else {
            continue;
        };
        let work = left.len() + right.len();
        vm.budget.charge(slot.node.at, work, work * 80)?;
        if left.iter().map(|p| p.0).eq(right.iter().map(|p| p.0)) {
            if left.iter().any(|p| p.0 == 'Z') {
                closed.push((keys, left, right));
            } else {
                record(&mut motion, &left, &right);
            }
        } else {
            cuts.push((slot.node.at, keys, left, right));
        }
    }
    // Keep the witnesses independent of ring traversal and paint order.
    for (keys, left, right) in &mut closed {
        if align_ring(left, right, &motion) {
            keys.last_mut().unwrap().1 = encode(right);
        }
    }
    for (_, left, right) in closed {
        record(&mut motion, &left, &right);
    }
    for (at, keys, mut left, right) in cuts {
        let targets: HashSet<_> = right
            .into_iter()
            .filter(|p| p.0 != 'Z')
            .map(|p| p.1)
            .collect();
        let mut changed = false;
        for (op, x) in &mut left {
            if *op != 'Z' {
                if let Some(Some(y)) = motion.get(x) {
                    if x != y && targets.contains(y) {
                        *x = *y;
                        changed = true;
                    }
                }
            }
        }
        if changed {
            let pose = encode(&left);
            vm.budget.charge(at, left.len(), pose.len())?;
            keys.insert(keys.len() - 1, (i, pose));
        }
    }
    Ok(())
}

impl Slot {
    fn new(mut node: Node) -> Self {
        let children = std::mem::take(&mut node.children)
            .into_iter()
            .map(Self::new)
            .collect();
        Self {
            node,
            children,
            changes: IndexMap::new(),
            toggles: vec![],
        }
    }

    fn matches(&self, n: &Node) -> bool {
        let a = &self.node;
        // A keyed fragment can expand to multiple sibling roots. Each root
        // keeps its own local site under the same keyed ancestor.
        fn keyed(node: &Node) -> Option<&vela_stdlib::value::Logical> {
            use vela_stdlib::value::Part;
            node.placement
                .as_ref()
                .filter(|p| {
                    p.instance.1.iter().any(|part| {
                        matches!(part, Part::Label(_) | Part::Index(_) | Part::Object(_))
                    })
                })
                .map(|p| p.instance.as_ref())
        }
        let keyed = match (keyed(a), keyed(n)) {
            (None, None) => false,
            (Some(x), Some(y)) if x == y && a.series == n.series => true,
            _ => return false,
        };
        a.name == n.name
            && (keyed
                || a.attrs.contains_key("id")
                || a.series == n.series && a.at == n.at && a.file == n.file)
            && a.namespace == n.namespace
            && a.value == n.value
            && a.target == n.target
            && a.attrs.len() == n.attrs.len()
            && n.attrs.iter().all(|(k, v)| {
                a.attrs
                    .get(k)
                    .is_some_and(|prev| prev == v || animatable(k))
            })
    }

    fn visible(&mut self, i: usize, visible: bool) -> Result<()> {
        if (self.toggles.len() % 2 == 0) != visible {
            if !self.node.is_element()
                || self.node.attrs.contains_key("display")
                || !matches!(
                    self.node.local(),
                    "g" | "path"
                        | "circle"
                        | "ellipse"
                        | "rect"
                        | "line"
                        | "polyline"
                        | "polygon"
                        | "use"
                        | "text"
                        | "clipPath"
                )
            {
                return Err(unsupported(
                    self.node.at,
                    &format!(
                        "Changing the structure of {} cannot be sampled safely",
                        self.node.name
                    ),
                ));
            }
            self.toggles.push(i);
        }
        Ok(())
    }

    fn observe(&mut self, n: Node, i: usize, vm: &mut Execution) -> Result<()> {
        self.visible(i, true)?;
        for (k, v) in n.attrs {
            let base = &self.node.attrs[&k];
            let old = self
                .changes
                .get(&k)
                .and_then(|a| a.last())
                .map_or(base, |p| &p.1);
            if *old == v {
                continue;
            }
            if v.contains(';')
                || base.contains(';')
                || v.is_empty()
                || base.is_empty()
                || self.node.namespace != crate::svg::SVG
                || matches!(
                    self.node.local(),
                    "script" | "style" | "foreignObject" | "image" | "a" | "svg"
                )
                || self.node.attrs.contains_key("style")
            {
                return Err(unsupported(
                    n.at,
                    &format!("Cannot safely sample {}.{k}", n.name),
                ));
            }
            vm.budget
                .charge(n.at, 1, v.len() + std::mem::size_of::<(usize, String)>())?;
            let v = if v.len() > 10 {
                v.parse::<f64>().map(short).unwrap_or(v)
            } else {
                v
            };
            self.changes
                .entry(k)
                .or_insert_with(|| vec![(0, base.clone())])
                .push((i, v));
        }
        // Keep the common prefix. Reuse a later slot only when its earlier
        // siblings are absent, otherwise insert before them. No sorting.
        let mut j = 0;
        let mut incoming = n.children.into_iter();
        while let Some(child) = incoming.next() {
            if !self.children.get(j).is_some_and(|s| s.matches(&child)) {
                // Repeated runs of similar paths may expand before an
                // anchored definition. Never consume the anchor to make
                // room for another path from that run.
                let skip = self.children[j..]
                    .iter()
                    .take_while(|slot| {
                        child.attrs.contains_key("id")
                            || !matches!((slot.node.series, child.series), (Some(a), Some(b)) if a > b)
                    })
                    .position(|s| s.matches(&child))
                    .filter(|count| {
                        child.local() == "defs"
                            || child.attrs.contains_key("id")
                            || !self.children[j..j + count].iter().any(|s| {
                                s.node.local() == "defs"
                                    || s.node.attrs.contains_key("id")
                                        && s.node.local() != "clipPath"
                            }) && !incoming
                                .as_slice()
                                .first()
                                .is_some_and(|next| self.children[j].matches(next))
                    });
                if let Some(count) = skip {
                    for s in &mut self.children[j..j + count] {
                        s.visible(i, false)?;
                    }
                    j += count;
                } else {
                    if !inert(&child) {
                        return Err(unsupported(child.at, "Cannot insert active SVG content"));
                    }
                    let mut slot = Slot::new(child);
                    slot.visible(0, false)?;
                    slot.visible(i, true)?;
                    self.children.insert(j, slot);
                    j += 1;
                    continue;
                }
            }
            self.children[j].observe(child, i, vm)?;
            j += 1;
        }
        for s in &mut self.children[j..] {
            s.visible(i, false)?;
        }
        bridge(&mut self.children, i, vm)
    }

    fn emit(self, out: &mut Output) -> Result<Node> {
        let mut node = self.node;
        if let Some(id) = node.attrs.get("id") {
            if !out.ids.insert(id.clone()) {
                return Err(unsupported(
                    node.at,
                    &format!("Changing or duplicate SVG id {id}"),
                ));
            }
        }
        out.count(node.at)?;
        for child in self.children {
            node.children.push(child.emit(out)?);
        }
        if !self.toggles.is_empty() {
            let mut keys = vec![(0, "inline".to_string())];
            for (i, t) in self.toggles.into_iter().enumerate() {
                if t == 0 {
                    keys.clear();
                }
                keys.push((t, if i % 2 == 0 { "none" } else { "inline" }.into()));
            }
            node.attrs.insert("display".into(), keys[0].1.clone());
            out.track(&mut node, "display", keys, true, None)?;
        }
        for (k, mut keys) in self.changes {
            if k == "d" && node.series.is_some() {
                for (_, d) in &mut keys {
                    if d.contains(['h', 'v', 'H', 'V']) {
                        if let Some(poly) = contour(d) {
                            *d = encode(&poly);
                        }
                    }
                }
            }
            if k == "transform" {
                out.transform(&mut node, keys)?;
            } else {
                // Hiding a surface and changing the occupant of a projected
                // paint slot are cuts, not morphs between unrelated polygons.
                let discrete = node.generated_order().is_some() && node.series.is_none()
                    || matches!(k.as_str(), "fill" | "stroke" | "stop-color");
                out.track(&mut node, &k, keys, discrete, None)?;
            }
        }
        Ok(node)
    }
}

struct Output<'a> {
    vm: &'a mut Execution,
    duration: f64,
    uniform: bool,
    times: &'a [f64],
    repeat: bool,
    ids: HashSet<String>,
    tracks: usize,
}

impl Output<'_> {
    // Shorten a sampled track only if the entire uniform sequence repeats.
    // This is an encoding of those samples, never a proof about the program.
    fn period(&self, keys: &Keys) -> usize {
        let n = self.times.len() - 1;
        if !self.repeat || !self.uniform || keys.len() < 4 {
            return n;
        }
        let mut v = vec![keys[0].1.as_str(); n + 1];
        let mut before = vec![None; n + 1];
        for (i, (start, value)) in keys.iter().enumerate() {
            let end = keys.get(i + 1).map_or(n + 1, |k| k.0);
            if *start == end {
                before[*start] = Some(value.as_str());
            }
            v[*start..end].fill(value);
        }
        (2..=n / 2)
            .find(|&p| n % p == 0 && v[p..n] == v[..n - p] && before[p + 1..] == before[1..=n - p])
            .unwrap_or(n)
    }

    fn count(&mut self, at: usize) -> Result<()> {
        self.vm.budget.node_count += 1;
        if self.vm.budget.node_count > self.vm.budget.limits.nodes {
            return Err(self
                .vm
                .budget
                .exceeded(at, "nodes", self.vm.budget.node_count));
        }
        Ok(())
    }

    fn transform(&mut self, node: &mut Node, keys: Keys) -> Result<()> {
        // QR factorization in SVG multiplication order. Unwrap rotation so
        // a smooth crossing of 180 degrees doesn't spin backwards.
        let mut parts: [Keys; 4] = Default::default();
        let mut prev = 0.;
        for (i, text) in keys {
            let [a, b, c, d, x, y] = Matrix::parse(&text, node.at)?.affine2d(node.at)?;
            let sx = a.hypot(b);
            let (angle, sy, skew) = if sx == 0. {
                ((-c).atan2(d).to_degrees(), c.hypot(d), 0.)
            } else {
                (
                    b.atan2(a).to_degrees(),
                    (a * d - b * c) / sx,
                    ((a * c + b * d) / (sx * sx)).atan().to_degrees(),
                )
            };
            let angle = angle + 360. * ((prev - angle) / 360.).round();
            prev = angle;
            let pair = |a, b| format!("{} {}", short(a), short(b));
            for (part, value) in
                parts
                    .iter_mut()
                    .zip([pair(x, y), short(angle), pair(sx, sy), short(skew)])
            {
                if part.last().is_none_or(|p| p.1 != value) {
                    part.push((i, value));
                }
            }
        }
        let mut additive = false;
        for (keys, (kind, identity)) in parts.into_iter().zip([
            ("translate", "0 0"),
            ("rotate", "0"),
            ("scale", "1 1"),
            ("skewX", "0"),
        ]) {
            if keys.len() == 1 && keys[0].1 == identity {
                continue;
            }
            self.track(
                node,
                "transform",
                keys,
                node.generated_order().is_some() && node.series.is_none(),
                Some((kind, additive)),
            )?;
            additive = true;
        }
        Ok(())
    }

    fn track(
        &mut self,
        node: &mut Node,
        name: &str,
        keys: Keys,
        discrete: bool,
        transform: Option<(&str, bool)>,
    ) -> Result<()> {
        let at = node.fields.get(name).map_or(node.at, |f| f.value);
        let mut a = Node::new(
            if transform.is_some() {
                "animateTransform"
            } else {
                "animate"
            },
            at,
        );
        a.file = node.file;
        a.calls.clone_from(&node.calls);
        a.call_files.clone_from(&node.call_files);
        a.trace.clone_from(&node.trace);
        if let Some((kind, additive)) = transform {
            a.attrs.insert("type".into(), kind.into());
            if additive {
                a.attrs.insert("additive".into(), "sum".into());
            }
        }
        a.attrs.insert("attributeName".into(), name.into());
        let repeated = keys.windows(2).any(|p| p[0].0 == p[1].0);
        let period = self.period(&keys);
        let span = self.times[period];
        a.attrs
            .insert("dur".into(), format!("{}s", decimal(self.duration * span)));
        finish(&mut a, self.repeat);
        let mut values = vec![];
        let mut times = vec![];
        let keys = &keys[..keys.partition_point(|(i, _)| *i <= period)];
        // A mismatched pair has no meaningful morph. Hold the previous pose
        // until this sample and put both poses at the same instant. The next
        // compatible interval can then move on the original clock.
        let mut cuts = vec![];
        if !discrete && matches!(name, "d" | "points") {
            let mut prev = None;
            for (_, v) in keys {
                let next = crate::svg::validation::sample_signature(node, name, v)?;
                cuts.push(prev.is_some() && prev != next);
                prev = next;
            }
        }
        let discrete = discrete || cuts.len() > 1 && cuts[1..].iter().all(|&cut| cut);
        let mut has_cut = repeated;
        for (j, (i, v)) in keys.iter().enumerate() {
            times.push(stamp(self.times[*i] / span));
            values.push(v.as_str());
            if !discrete {
                let last = if cuts.get(j + 1) == Some(&true) {
                    has_cut = true;
                    keys[j + 1].0
                } else {
                    keys.get(j + 1).map_or(period + 1, |p| p.0) - 1
                };
                if last > *i {
                    times.push(stamp(self.times[last] / span));
                    values.push(v);
                }
            }
        }
        if discrete {
            a.attrs.insert("calcMode".into(), "discrete".into());
        }
        if discrete || has_cut || times.len() != period + 1 || !self.uniform {
            a.attrs.insert("keyTimes".into(), times.join(";"));
        }
        a.attrs.insert("values".into(), values.join(";"));
        for v in a.attrs.values() {
            if v.len() > self.vm.budget.limits.string {
                return Err(self.vm.budget.exceeded(at, "string", v.len()));
            }
        }
        let bytes = std::mem::size_of::<Node>() + a.attrs.values().map(String::len).sum::<usize>();
        self.vm.budget.charge(at, keys.len(), bytes)?;
        self.count(at)?;
        crate::svg::validation::validate(&a, Some(node), true)?;
        self.tracks += 1;
        node.children.push(a);
        Ok(())
    }
}

fn stamp(v: f64) -> String {
    decimal((v * 1e8).round() / 1e8)
}

fn short(v: f64) -> String {
    decimal((v * 1e6).round() / 1e6)
}

pub(super) fn install(
    program: &Program,
    vm: &mut Execution,
    duration: f64,
    repeat: bool,
    at: usize,
) -> Result<()> {
    if vm.document.opaque {
        return Err(unsupported(
            at,
            "Cannot replay host imports or opaque documents",
        ));
    }
    let times = schedule(program, duration, vm.budget.output_bytes)?;
    normalize(&mut vm.document.nodes);
    let mut tree = Slot::new(Node {
        children: vm.document.nodes.clone(),
        ..Default::default()
    });
    let mut options = vm.options.clone();
    options.cache = None;
    options.svg_only = true;
    options.observe = false;
    options.steps = false;
    options.snapshots = false;
    let mut scratch = 0;
    for (i, u) in times.iter().enumerate().skip(1) {
        let mut frame = Execution::with_providers(options.clone(), vm.providers);
        frame.external.tape = vm.external.tape.reader();
        frame.budget.cancel = vm.budget.cancel.take();
        // A periodic source may reset exactly at the boundary (e.g. a
        // petal turns to its neighbour). Approach it from the left, then
        // let SMIL repeat instead of interpolating backwards to frame zero.
        let phase = if repeat && *u == 1. { 1. - 1e-8 } else { *u };
        let clock = Time((duration * phase * 1e9).round() as i64, 1_000_000_000);
        let result = frame.run_with(Target::Document, clock, program, |_, _, _| Ok(()));
        vm.budget.cancel = frame.budget.cancel.take();
        result?;
        frame.external.tape.finish()?;
        vm.budget.charge(
            at,
            frame.budget.steps,
            frame.budget.allocated.saturating_sub(scratch),
        )?;
        scratch = scratch.max(frame.budget.allocated);
        normalize(&mut frame.document.nodes);
        tree.observe(
            Node {
                children: std::mem::take(&mut frame.document.nodes),
                ..Default::default()
            },
            i,
            vm,
        )?;
    }
    vm.budget.node_count = 0;
    let mut out = Output {
        vm,
        duration,
        uniform: times
            .iter()
            .enumerate()
            .all(|(i, t)| (*t - i as f64 / (times.len() - 1) as f64).abs() < 1e-10),
        times: &times,
        repeat,
        ids: HashSet::new(),
        tracks: 0,
    };
    let mut nodes = vec![];
    for child in tree.children {
        nodes.push(child.emit(&mut out)?);
    }
    if out.tracks == 0 {
        return Err(unsupported(
            at,
            "No changing SVG fields found at the sampled times",
        ));
    }
    vm.document
        .svg_stats
        .insert("sampled_intervals".into(), times.len() - 1);
    vm.document.nodes = nodes;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(start: &str, end: &str) -> Slot {
        let mut node = Node::new("path", 0);
        node.series = Some((0, 1, 0));
        let mut slot = Slot::new(node);
        slot.changes
            .insert("d".into(), vec![(0, start.into()), (1, end.into())]);
        slot
    }

    #[test]
    fn a_translated_ring_can_change_its_start_without_twisting() {
        let a = contour("M0 0H10V1H0Z").unwrap();
        let mut b = contour("M11 5V6H1V5Z").unwrap();
        assert!(align_ring(&a, &mut b, &Motion::new()));
        assert_eq!(encode(&b), "M1 5L11 5L11 6L1 6Z");
        let mut changed = contour("M11 5V6H3V5Z").unwrap();
        assert!(!align_ring(&a, &mut changed, &Motion::new()));
    }

    #[test]
    fn a_shared_edge_identifies_a_rotated_deforming_ring_across_a_cut() {
        let ring = || channel("M0 0H4V3H0Z", "M2 5L1 1L6 1L7 4Z");
        let clipped = || channel("M0 0H4V2Z", "M1 1L6 1L7 2L2 2Z");
        let edge = || channel("M0 0H4V3", "M1 1L6 1L7 4");
        let mut vm = Execution::new(Default::default());
        for mut slots in [[ring(), clipped(), edge()], [edge(), clipped(), ring()]] {
            bridge(&mut slots, 1, &mut vm).unwrap();
            assert_eq!(slots[1].changes["d"][1], (1, "M1 1L6 1L4 2Z".into()));
            assert!(slots
                .iter()
                .any(|s| s.changes["d"][1].1 == "M1 1L6 1L7 4L2 5Z"));
        }
        let mut wrap = [ring(), channel("M0 3V0H4", "M2 5L1 1L6 1")];
        bridge(&mut wrap, 1, &mut vm).unwrap();
        assert_eq!(wrap[0].changes["d"][1].1, "M1 1L6 1L7 4L2 5Z");
        let mut repeated = [channel("M0 0H4V3H0Z", "M6 1L1 1L6 1L7 4Z"), edge()];
        bridge(&mut repeated, 1, &mut vm).unwrap();
        assert_eq!(repeated[0].changes["d"][1].1, "M6 1L1 1L6 1L7 4Z");
        // A single matching point, a conflicting witness or inconsistent
        // offsets must not be enough to relabel the other corners.
        for mut slots in [
            vec![ring(), channel("M0 0H2", "M1 1H3")],
            vec![ring(), edge(), channel("M4 0H2", "M1 1H3")],
            vec![ring(), channel("M0 0H4V3", "M1 1L6 1L2 5")],
        ] {
            bridge(&mut slots, 1, &mut vm).unwrap();
            assert_eq!(slots[0].changes["d"][1].1, "M2 5L1 1L6 1L7 4Z");
        }
    }

    #[test]
    fn cut_keeps_only_unambiguous_shared_vertices_in_the_same_space() {
        let clipped = || channel("M0 0L2 2L4 4Z", "M10 0L8 8Z");
        let moving = || channel("M0 0H1", "M10 0L11 1");
        let mut vm = Execution::new(Default::default());
        let mut siblings = [clipped(), moving()];
        bridge(&mut siblings, 1, &mut vm).unwrap();
        assert_eq!(siblings[0].changes["d"][1], (1, "M10 0L2 2L4 4Z".into()));
        let mut transformed = moving();
        transformed
            .node
            .attrs
            .insert("transform".into(), "translate(1)".into());
        let mut hidden = moving();
        hidden.toggles.push(1);
        for mut siblings in [
            vec![clipped(), moving(), channel("M0 0H1", "M11 0H12")],
            vec![clipped(), channel("M0 0H1", "M20 0H21")],
            vec![clipped(), transformed],
            vec![clipped(), hidden],
        ] {
            bridge(&mut siblings, 1, &mut vm).unwrap();
            assert_eq!(siblings[0].changes["d"].len(), 2);
        }
    }
}
