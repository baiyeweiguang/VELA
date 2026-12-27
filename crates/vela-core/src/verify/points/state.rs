//! Compare corresponding geometry and paint in two decoded SVG states.
//! No frame rasterization or floating-point decisions enter a proof.
use super::*;
use num_traits::Signed;
use serde_json::{json, Value};
pub(super) mod paint;
pub(super) mod sample;
pub(super) mod shape;
mod velocity;
use paint::Paint;
use sample::{Frame, Sample};

pub(in crate::verify) enum Limit {
    Approx,
    Exact,
    Geometry(Q, bool),
}
pub(in crate::verify) struct Instant(pub Q, pub bool);
impl Instant {
    pub(super) fn phase(&self, t: &Q, d: &Q) -> Q {
        let u = (t % d) / d;
        if self.1 && u.is_zero() {
            Q::one()
        } else {
            u
        }
    }
}
struct Step {
    track: Track,
    rows: [Vec<Range>; 2],
    rates: [Vec<Range>; 2],
    same_input: bool,
}
fn equal_values(a: &[Range], b: &[Range]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(l, r)| l.lo == l.hi && r.lo == r.hi && l.lo == r.lo)
}
impl Step {
    fn same(&self) -> bool {
        self.same_input
            || equal_values(&self.rows[0], &self.rows[1])
                && equal_values(&self.rates[0], &self.rates[1])
    }
    fn exact_rows(&self) -> Check<[Vec<&Q>; 2]> {
        let exact = |i: usize| {
            self.rows[i]
                .iter()
                .map(Range::singleton)
                .collect::<Check<_>>()
        };
        Ok([exact(0)?, exact(1)?])
    }
}
#[derive(Default)]
struct Chain {
    steps: Vec<Step>,
    velocity: bool,
}
impl Chain {
    fn push(&mut self, node: &Node, times: &[Instant; 2], fuel: &mut usize) -> Check<()> {
        for track in read_tracks(node, node.name == "svg", true)? {
            charge(fuel, track.keys.len() * 4)?;
            let phases = times.each_ref().map(|t| {
                track
                    .period
                    .as_ref()
                    .map_or_else(Q::zero, |d| t.phase(&t.0, d))
            });
            let same_input = phases[0] == phases[1] && (!self.velocity || times[0].1 == times[1].1);
            let mut sample = |i: usize| -> Check<(Vec<Range>, Vec<Range>)> {
                let (mut v, rate) = track.sample(&phases[i], times[i].1, self.velocity, fuel)?;
                if track.kind == Kind::Rotate {
                    let shift = (&v[0].lo / int(360)).floor() * int(360);
                    v[0].lo -= &shift;
                    v[0].hi -= shift;
                }
                if matches!(track.kind, Kind::SkewX | Kind::SkewY) && v[0].lo == v[0].hi {
                    v[0] = Range::point(skew_angle(&v[0].lo)?);
                }
                Ok((v, rate))
            };
            let (a, da) = sample(0)?;
            let (b, db) = if same_input {
                (a.clone(), da.clone())
            } else {
                sample(1)?
            };
            self.steps.push(Step {
                track,
                rows: [a, b],
                rates: [da, db],
                same_input,
            });
        }
        if self.steps.len() > 256 {
            return Err("Too many nested transforms".into());
        }
        Ok(())
    }
    fn same(&self) -> bool {
        self.steps.iter().all(Step::same)
    }
    fn compare_widths(&self, w: [&Q; 2], ctx: &mut Comparison) -> Check<()> {
        if self.same() && w[0] == w[1] {
            return Ok(());
        }
        let mut widths = [w[0].clone(), w[1].clone()];
        for step in &self.steps {
            for (n, r) in widths.iter_mut().zip(&step.rows) {
                match step.track.kind {
                    Kind::Rotate | Kind::Translate => (),
                    Kind::Scale if r[0].singleton()?.abs() == r[1].singleton()?.abs() => {
                        *n *= r[0].lo.abs()
                    }
                    _ => return self.bound_widths(w, ctx),
                }
            }
        }
        ctx.length("stroke-width", &(&widths[0] - &widths[1]).abs());
        if let Some(failure) = &mut ctx.failure {
            failure["values"] = json!(widths.map(|v| show(&(v * &ctx.scale))));
        }
        Ok(())
    }

    // For nonuniform transforms bound the change for every unit direction.
    // Propagate ||Ax-By|| ≤ ||A|| ||x-y|| + ||A-B|| ||y||. An upper
    // bound exceeding tolerance is inconclusive, never a counterexample.
    fn bound_widths(&self, w: [&Q; 2], ctx: &mut Comparison) -> Check<()> {
        let mut delta = (w[0] - w[1]).abs();
        let mut radius = w[1].abs();
        for step in self.steps.iter().rev() {
            charge(ctx.fuel, 4)?;
            if step.track.kind == Kind::Translate {
                continue;
            }
            let [x, y] = step.exact_rows()?;
            let (a, b, d) = match step.track.kind {
                Kind::Translate => continue,
                Kind::Rotate => {
                    let angle = (x[0] - y[0]).abs();
                    let short = (&int(360) - &angle).min(angle);
                    (Q::one(), Q::one(), short * trajectory::pi().hi / int(180))
                }
                Kind::Scale => (
                    x[0].abs().max(x[1].abs()),
                    y[0].abs().max(y[1].abs()),
                    (x[0] - y[0]).abs().max((x[1] - y[1]).abs()),
                ),
                Kind::Matrix => {
                    let n: Q = x[..4].iter().map(|v| v.abs()).sum();
                    (n.clone(), n, Q::zero())
                }
                Kind::SkewX | Kind::SkewY => {
                    let u = tangent(&Range::point(x[0].clone()))?;
                    let v = tangent(&Range::point(y[0].clone()))?;
                    let d = if x == y {
                        Q::zero()
                    } else {
                        u.op("-", &v)?.abs().hi
                    };
                    (Q::one() + u.abs().hi, Q::one() + v.abs().hi, d)
                }
            };
            delta = a * delta + d * &radius;
            radius *= b;
            Range {
                lo: Q::zero(),
                hi: radius.clone().max(delta.clone()),
            }
            .bounded()?;
        }
        if delta * &ctx.scale > ctx.limit {
            return Err("Inconclusive stroke width under a nonuniform transform".into());
        }
        Ok(())
    }
    fn delta(&self, a: &shape::Motion, b: &shape::Motion, fuel: &mut usize) -> Check<Point> {
        charge(
            fuel,
            1 + self.steps.len() * if self.velocity { 10 } else { 4 },
        )?;
        let same_position = equal_values(&a.position, &b.position)
            && self
                .steps
                .iter()
                .all(|s| s.same_input || equal_values(&s.rows[0], &s.rows[1]));
        if same_position && equal_values(&a.rate, &b.rate) && self.same() {
            return Ok([scalar(0), scalar(0)]);
        }
        // A common rotating frame cancels from a velocity difference only
        // when the underlying points coincide or angular speed is zero.
        let start = self
            .steps
            .iter()
            .take_while(|s| {
                s.same()
                    && match s.track.kind {
                        Kind::Translate => true,
                        Kind::Rotate => {
                            !self.velocity
                                || same_position
                                || s.rates[0][0].singleton().is_ok_and(Zero::is_zero)
                        }
                        _ => false,
                    }
            })
            .count();
        let (x, y) = (self.map_point(a, 0, start)?, self.map_point(b, 1, start)?);
        Ok([x[0].op("-", &y[0])?, x[1].op("-", &y[1])?])
    }
    fn map_point(&self, a: &shape::Motion, i: usize, start: usize) -> Check<Point> {
        let mut p = a.position.clone();
        let mut speed = a.rate.clone();
        for step in self.steps[start..].iter().rev() {
            let args = &step.rows[i];
            let mapped = step.track.apply_piece(&p, args)?;
            if self.velocity {
                speed = step.derivative(i, &p, &speed, &mapped, args)?
            }
            p = mapped;
        }
        Ok(if self.velocity { speed } else { p })
    }
}

struct Comparison<'a> {
    scene: &'a Scene,
    fuel: &'a mut usize,
    times: [Instant; 2],
    scale: Q,
    limit: Q,
    unit: &'static str,
    appearance: bool,
    velocity: bool,
    color_limit: Q,
    path: String,
    route: Vec<usize>,
    failure: Option<Value>,
    measurement: Option<Value>,
    parameter: Option<Q>,
    clipped: usize,
}
impl Scene {
    pub(in crate::verify) fn compare_states(
        &self,
        id: &str,
        times: [Instant; 2],
        limit: Limit,
        velocity: bool,
        fuel: &mut usize,
        trace: &mut Trace,
    ) -> Check<(Option<Value>, Value)> {
        if times
            .iter()
            .any(|t| t.0 < Q::zero() || t.1 && t.0.is_zero())
        {
            return Err("Expected nonnegative times and positive left limits".into());
        }
        let root = &self.elements.first().ok_or("Missing SVG")?.node;
        let index = self
            .ids
            .get(id)
            .copied()
            .or_else(|| (id == "svg").then_some(0))
            .ok_or_else(|| format!("Unknown SVG id {id}"))?;
        let limit = if velocity && matches!(limit, Limit::Exact) {
            Limit::Geometry(Q::zero(), false)
        } else {
            limit
        };
        let pixels = match limit {
            Limit::Geometry(_, px) => px,
            _ => root.attrs.contains_key("width") && root.attrs.contains_key("height"),
        };
        let scale = if pixels {
            let dimension = |key: &str| {
                let raw = get(root, key);
                Sample::constant(raw.strip_suffix("px").unwrap_or(raw))
                    .scalar()
                    .map_err(|_| "Expected a fixed viewport for px(...)".to_owned())
            };
            let w = dimension("width")?;
            let h = dimension("height")?;
            if w <= Q::zero() || h <= Q::zero() {
                return Err("Expected positive viewport dimensions".into());
            }
            if root.attrs.contains_key("viewBox") {
                let v = numbers(get(root, "viewBox"))?;
                if v.len() != 4
                    || v[2] <= Q::zero()
                    || v[3] <= Q::zero()
                    || !matches!(
                        get(root, "preserveAspectRatio"),
                        "" | "xMidYMid" | "xMidYMid meet"
                    )
                {
                    return Err("Expected a uniform SVG viewport".into());
                }
                (w / &v[2]).min(h / &v[3])
            } else {
                Q::one()
            }
        } else {
            Q::one()
        };
        let (limit, appearance, color_limit) = match limit {
            Limit::Approx => (int(15) / int(100), true, int(1) / int(255)),
            Limit::Exact => (Q::zero(), true, Q::zero()),
            Limit::Geometry(e, _) if e >= Q::zero() => (e, false, Q::zero()),
            _ => return Err("Expected a nonnegative geometric tolerance".into()),
        };
        let mut ctx = Comparison {
            scene: self,
            fuel,
            times,
            scale,
            limit,
            velocity,
            unit: match (pixels, velocity) {
                (true, true) => "CSS px/s",
                (false, true) => "user units/s",
                (true, false) => "CSS px",
                (false, false) => "user units",
            },
            appearance,
            color_limit,
            path: String::new(),
            route: vec![],
            failure: None,
            measurement: None,
            parameter: None,
            clipped: 0,
        };
        let mut ancestors = vec![];
        let mut parent = self.elements[index].parent;
        while let Some(i) = parent {
            ancestors.push(i);
            parent = self.elements[i].parent;
        }
        ancestors.reverse();
        let mut chain = Chain {
            steps: vec![],
            velocity,
        };
        let mut paint = [Paint::default(), Paint::default()];
        for i in ancestors {
            let n = &self.elements[i].node;
            if n.name != "g" && !(i == 0 && n.name == "svg") {
                return Err("Unsupported ancestor".into());
            }
            if ctx
                .enter(n, &mut chain, &mut paint)
                .inspect_err(|_| {
                    trace.blocked_element = Some(format!("ancestor {}[{}]", n.name, i));
                })?
                .is_none()
            {
                return Ok((None, ctx.summary(id)));
            }
        }
        ctx.visit(index, &mut chain, paint, 0).inspect_err(|_| {
            trace.state = ctx.measurement.take();
            trace.blocked_element = Some(ctx.path.clone());
            trace.local_objects = ctx.local_targets();
        })?;
        if let Some(v) = &mut ctx.failure {
            v["object"] = json!(id);
            v["times"] = json!(ctx.times.each_ref().map(|t| format!(
                "{}{}",
                show(&t.0),
                if t.1 { "⁻" } else { "" }
            )));
        }
        let summary = ctx.summary(id);
        Ok((ctx.failure, summary))
    }
}
impl<'a> Comparison<'a> {
    // The traversal stack is retained on failure. Only suggest named
    // branches outside that route, never descendants of a blocked transform.
    fn local_targets(&self) -> Vec<String> {
        let mut targets = vec![];
        let mut budget = 256usize;
        for pair in self.route.windows(2).rev() {
            let parent = &self.scene.elements[pair[0]];
            if !matches!(parent.node.name.as_str(), "g" | "svg") {
                continue;
            }
            let mut pending = parent
                .children
                .iter()
                .take(budget)
                .copied()
                .rev()
                .collect::<Vec<_>>();
            while let Some(i) = pending.pop() {
                if budget == 0 || targets.len() == 3 {
                    return targets;
                }
                budget -= 1;
                if i == pair[1] {
                    continue;
                }
                let e = &self.scene.elements[i];
                match e.node.name.as_str() {
                    "g" | "path" | "rect" | "line" | "circle" | "ellipse" | "polygon"
                    | "polyline" | "use" => (),
                    _ => continue,
                }
                if let Some(id) = e.node.attrs.get("id") {
                    if id.len() <= 128 {
                        targets.push(id.clone());
                        continue;
                    }
                }
                pending.extend(e.children.iter().take(budget).copied().rev());
            }
        }
        targets
    }
    fn summary(&self, id: &str) -> Value {
        let mut report = json!({
            "object":id,
            "times":self.times.each_ref().map(|t|format!("{}{}",show(&t.0),if t.1{"⁻"}else{""})),
            "unit":self.unit,
            "channel_limit":self.appearance.then(||self.color_limit.to_string())
        });
        report[if self.velocity {
            "velocity_limit"
        } else {
            "geometry_limit"
        }] = json!(show(&self.limit));
        report
    }
    fn fail(&mut self, kind: &str, delta: &Q, limit: &Q, unit: &str) {
        if self.failure.is_none() {
            self.failure = Some(
                json!({"element":self.path,"attribute":kind,"difference":show(delta),"limit":show(limit),"unit":unit}),
            )
        }
    }
    fn length(&mut self, kind: &str, d: &Q) {
        let delta = d * &self.scale;
        if delta > self.limit {
            self.fail(kind, &delta, &self.limit.clone(), self.unit)
        }
    }
    fn lookup(&self, id: &str) -> Check<usize> {
        self.scene
            .ids
            .get(id)
            .copied()
            .ok_or_else(|| format!("Unresolved reference {id}"))
    }
    fn enter(
        &mut self,
        n: &'a Node,
        chain: &mut Chain,
        paint: &mut [Paint<'a>; 2],
    ) -> Check<Option<Frame<'a>>> {
        charge(self.fuel, 1)?;
        chain.push(n, &self.times, self.fuel)?;
        let frame = Frame::read(n, &self.times, self.velocity, self.fuel)?;
        if self.appearance && self.clipped == 0 {
            for (i, p) in paint.iter_mut().enumerate() {
                p.update(&frame, i)?
            }
            if paint.iter().all(Paint::hidden) || get(n, "display") == "none" {
                return Ok(None);
            }
        }
        if let Some(s) = n.attrs.get("clip-path").filter(|s| *s != "none") {
            let index = self.lookup(reference(s)?)?;
            if self.scene.elements[index].node.name != "clipPath" || self.clipped > 0 {
                return Err("Unsupported clip reference".into());
            }
            self.clipped += 1;
            self.visit(index, chain, [Paint::default(), Paint::default()], 0)?;
            self.clipped -= 1;
        }
        Ok(Some(frame))
    }
    fn visit(
        &mut self,
        index: usize,
        chain: &mut Chain,
        mut paint: [Paint<'a>; 2],
        depth: usize,
    ) -> Check<()> {
        if depth > 48 {
            return Err("SVG subtree depth limit".into());
        }
        let e = &self.scene.elements[index];
        let n = &e.node;
        let len = chain.steps.len();
        let prefix = self.path.len();
        self.route.push(index);
        self.path.push_str(&format!("/{}[{}]", n.name, index));
        if let Some(id) = n.attrs.get("id") {
            self.path.push_str(&format!("#{id}"))
        }
        if let Some(frame) = self.enter(n, chain, &mut paint)? {
            if self.failure.is_some() {
                return Ok(());
            }
            match n.name.as_str() {
                "svg" if index != 0 => return Err("Unsupported nested viewport".into()),
                "clipPath" if !matches!(get(n, "clipPathUnits"), "" | "userSpaceOnUse") => {
                    return Err("Unsupported clipping units".into())
                }
                "svg" | "g" | "clipPath" => {
                    // Check immediate dependencies before solving expensive
                    // siblings. Descendants of hidden groups remain unvisited.
                    for &i in &e.children {
                        let child = &self.scene.elements[i].node;
                        if matches!(
                            child.name.as_str(),
                            "g" | "rect"
                                | "path"
                                | "circle"
                                | "ellipse"
                                | "use"
                                | "polygon"
                                | "polyline"
                                | "line"
                        ) {
                            charge(self.fuel, 1)?;
                            Frame::supported(child).inspect_err(|_| {
                                self.route.push(i);
                                self.path.push_str(&format!("/{}[{}]", child.name, i));
                                if let Some(id) = child.attrs.get("id") {
                                    self.path.push_str(&format!("#{id}"))
                                }
                            })?;
                        }
                    }
                    for &i in &e.children {
                        if matches!(
                            self.scene.elements[i].node.name.as_str(),
                            "defs"
                                | "clipPath"
                                | "linearGradient"
                                | "radialGradient"
                                | "title"
                                | "desc"
                                | "metadata"
                        ) {
                            continue;
                        }
                        self.visit(i, chain, paint.clone(), depth + 1)?;
                        if self.failure.is_some() {
                            break;
                        }
                    }
                }
                "use" => {
                    let href = n
                        .attrs
                        .get("href")
                        .or_else(|| n.attrs.get("xlink:href"))
                        .and_then(|v| v.strip_prefix('#'))
                        .ok_or("Expected a local use reference")?;
                    let f = &frame;
                    let offset = |i, rate| -> Check<Vec<Range>> {
                        Ok(vec![f.num("x", i, rate)?, f.num("y", i, rate)?])
                    };
                    chain.steps.push(Step {
                        track: Track {
                            kind: Kind::Translate,
                            keys: vec![],
                            period: None,
                            splines: vec![],
                        },
                        rows: [offset(0, false)?, offset(1, false)?],
                        rates: [offset(0, true)?, offset(1, true)?],
                        same_input: frame.unchanged(),
                    });
                    self.visit(self.lookup(href)?, chain, paint, depth + 1)?;
                }
                "path" | "line" | "rect" | "circle" | "ellipse" | "polygon" | "polyline"
                    if e.children.is_empty() =>
                {
                    let line = n.name == "line";
                    let check_paint = self.appearance && self.clipped == 0;
                    let hidden = check_paint && paint.iter().all(|p| p.invisible(line));
                    if !hidden
                        && (!chain.same()
                            || !frame
                                .same_geometry(self.velocity && self.times[0].1 != self.times[1].1))
                    {
                        self.shape(&frame, chain)?
                    }
                    if check_paint && !hidden && self.failure.is_none() {
                        paint[0].compare(&paint[1], self, chain, line)?
                    }
                }
                _ => return Err(format!("Unsupported SVG state on {}", n.name)),
            }
        }
        self.route.pop();
        self.path.truncate(prefix);
        chain.steps.truncate(len);
        Ok(())
    }
}
