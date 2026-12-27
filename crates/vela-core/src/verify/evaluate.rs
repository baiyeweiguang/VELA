mod coverage;
mod geometry;
use super::points::regions::Region;
use super::{
    artifact,
    ideal::{Definition, Definitions, JS_ADD, JS_SUB},
    linear::{Aff, Solver},
    number::*,
    Check, Claim, Scope,
};
use crate::{
    syntax::{Set, Term},
    Vm,
};
use num_traits::{ToPrimitive, Zero};
use serde_json::{json, Value as Json};
use std::{cell::OnceCell, collections::BTreeMap};

pub(super) struct Evidence<'a> {
    svg: Option<&'a [u8]>,
    wav: Option<&'a [u8]>,
    points: OnceCell<Check<std::rc::Rc<super::points::Scene>>>,
    circles: OnceCell<Check<artifact::Scene>>,
    wave: OnceCell<Check<artifact::Wav>>,
}
impl<'a> Evidence<'a> {
    pub(super) fn new(svg: Option<&'a [u8]>, wav: Option<&'a [u8]>) -> Self {
        Self {
            svg,
            wav,
            points: OnceCell::new(),
            circles: OnceCell::new(),
            wave: OnceCell::new(),
        }
    }
    fn points(&self) -> Check<&std::rc::Rc<super::points::Scene>> {
        self.points
            .get_or_init(|| {
                super::points::Scene::read(self.svg.ok_or("No exported SVG")?).map(std::rc::Rc::new)
            })
            .as_ref()
            .map_err(Clone::clone)
    }
    fn circles(&self) -> Check<&artifact::Scene> {
        self.circles
            .get_or_init(|| {
                Ok(artifact::Scene {
                    index: Some(self.points()?.clone()),
                    scale: self.points()?.scale()?,
                    circles: Default::default(),
                })
            })
            .as_ref()
            .map_err(Clone::clone)
    }
    fn wav(&self) -> Check<&artifact::Wav> {
        self.wave
            .get_or_init(|| artifact::wav(self.wav.ok_or("No exported WAV")?))
            .as_ref()
            .map_err(Clone::clone)
    }
}

#[derive(Clone, Debug)]
enum Val {
    N(Range),
    Pixels(Range),
    Linear(Aff),
    Bool(bool),
    Text(String),
    Vector(Vec<Val>),
    Set(Region),
    Event(usize),
    Array(String),
    Reference(super::trajectory::Reference),
    Radial(String, Q),
    Center(String, Q, [Q; 2]),
}
type Vars = BTreeMap<String, Val>;
fn num(q: Q) -> Val {
    Val::N(Range::point(q))
}
fn n(v: usize) -> Val {
    num(int(v))
}
fn real(v: f64) -> Val {
    num(crate::svg::seconds(v))
}
impl Val {
    fn region(&self) -> Check<Region> {
        match self {
            Val::Set(r) => Ok(r.clone()),
            Val::Vector(v) => match v.as_slice() {
                [x, y] => Ok(Region::point(x.range()?.clone(), y.range()?.clone())),
                _ => Err("Expected two coordinates".into()),
            },
            _ => Err("Expected a region or a 2D point".into()),
        }
    }
    fn affine(&self) -> Check<Aff> {
        if let Self::Linear(x) = self {
            Ok(x.clone())
        } else {
            Ok(Aff::scalar(self.exact()?.clone()))
        }
    }
    fn linear(x: Aff) -> Self {
        if let Some(c) = x.constant() {
            num(c.clone())
        } else {
            Self::Linear(x)
        }
    }
    fn range(&self) -> Check<&Range> {
        if let Self::N(x) = self {
            Ok(x)
        } else {
            Err("Expected a number".into())
        }
    }
    fn exact(&self) -> Check<&Q> {
        self.range()?.singleton()
    }
    fn index(&self) -> Check<usize> {
        let q = self.exact()?;
        q.to_integer()
            .to_usize()
            .filter(|_| q.is_integer())
            .ok_or_else(|| "Expected a nonnegative integer".into())
    }
    fn truth(&self) -> Check<bool> {
        match self {
            Self::Bool(v) => Ok(*v),
            _ => Err("Expected a proposition".into()),
        }
    }
    fn json(&self) -> Json {
        match self {
            Self::N(r) if r.lo == r.hi && r.lo.is_integer() => {
                r.lo.to_integer()
                    .to_i64()
                    .map_or_else(|| r.describe().into(), Json::from)
            }
            Self::N(r) | Self::Pixels(r) => r.describe().into(),
            Self::Bool(v) => json!(v),
            Self::Text(v) => json!(v),
            Self::Event(i) => json!(i),
            Self::Vector(v) => Json::Array(v.iter().map(Val::json).collect()),
            Self::Set(v) => v.summary(),
            _ => Json::Null,
        }
    }
}
struct Eval<'a> {
    trace: super::diagnostic::Trace,
    coverage: coverage::Coverage,
    scope: Scope,
    vm: Option<&'a Vm>,
    evidence: &'a Evidence<'a>,
    defs: &'a Definitions,
    globals: Vars,
    fuel: &'a mut usize,
    detail: Json,
    witness: Json,
    bounds: Vec<Json>,
    state_checks: Vec<Json>,
    used_algebra: bool,
    observed_peak: bool,
    induction: Option<Json>,
    solver: Option<Solver>,
    paths: usize,
    slices: usize,
    replay: bool,
    max_radial_error: Option<f64>,
    depth: usize,
}
fn uses_point(t: &Term) -> bool {
    match t {
        Term::Apply(op, xs) => {
            matches!(
                op.as_str(),
                "svg.point" | "@start" | "@end" | "@disk" | "@painted" | "@visible"
            ) || xs.iter().any(uses_point)
        }
        Term::Chain(_, xs) => xs.iter().any(uses_point),
        Term::Guard(_, x) | Term::Quantify(_, _, _, x) => uses_point(x),
        _ => false,
    }
}
impl Eval<'_> {
    fn anchor(
        &mut self,
        args: &[Term],
        local: &Vars,
    ) -> Check<(String, Range, super::points::Point)> {
        let [id, t, rest @ ..] = args else {
            return Err("Expected svg.point(id,t[,x,y])".into());
        };
        let Val::Text(id) = self.value(id, local)? else {
            return Err("Expected SVG id".into());
        };
        self.trace.object(&id);
        let t = self.value(t, local)?.range()?.clone();
        let p = match rest {
            [] => [Range::point(int(0)), Range::point(int(0))],
            [v] => {
                let Val::Vector(coords) = self.value(v, local)? else {
                    return Err("Expected a local [x,y] vector".into());
                };
                let [x, y] = coords.as_slice() else {
                    return Err("Expected a local [x,y] vector".into());
                };
                [x.range()?.clone(), y.range()?.clone()]
            }
            [x, y] => [
                self.value(x, local)?.range()?.clone(),
                self.value(y, local)?.range()?.clone(),
            ],
            _ => return Err("Expected svg.point(id,t[,x,y])".into()),
        };
        Ok((id, t, p))
    }
    fn relative_regions(&mut self, terms: &[Term], local: &Vars) -> Check<Option<[Region; 2]>> {
        let [Term::Apply(a, x), Term::Apply(b, y)] = terms else {
            return Ok(None);
        };
        if ![a, b]
            .iter()
            .all(|op| matches!(op.as_str(), "@disk" | "@painted"))
            || !matches!((x.get(1),y.get(1)),(Some(Term::Name(l)),Some(Term::Name(r))) if l==r)
        {
            return Ok(None);
        }
        let (left, time, _) = self.anchor(x, local)?;
        let (right, _, _) = self.anchor(y, local)?;
        let scene = self.evidence.points()?;
        let skip = scene.shared_frame([&left, &right], self.fuel)?;
        Ok(Some([
            scene.region(&left, a, &time, skip, self.fuel)?,
            scene.region(&right, b, &time, skip, self.fuel)?,
        ]))
    }
    fn anchor_distance(&mut self, terms: &[Term], local: &Vars) -> Option<Check<Val>> {
        let [Term::Apply(a, x), Term::Apply(b, y)] = terms else {
            return None;
        };
        if !matches!(a.as_str(), "svg.point" | "@start" | "@end")
            || !matches!(b.as_str(), "svg.point" | "@start" | "@end")
        {
            return None;
        }
        // The same bound time is essential for cancelling a common rotation.
        if !matches!((x.get(1),y.get(1)),(Some(Term::Name(l)),Some(Term::Name(r))) if l==r) {
            return None;
        }
        Some((|| {
            let (op_a, op_b) = (a, b);
            let (a, t, p) = self.anchor(x, local)?;
            let (b, _, q) = self.anchor(y, local)?;
            // Direct equality is at depth 2, the argument of a direct
            // norm/dist at depth 3. Deeper calls are subexpressions.
            if matches!(self.depth, 2 | 3) && self.trace.probing.is_none() {
                self.coverage.anchors(&a, &p, &b, &q);
            }
            Ok(Val::N(self.evidence.points()?.distance(
                (&a, p, op_a),
                (&b, q, op_b),
                &t,
                self.fuel,
                &mut self.trace,
            )?))
        })())
    }
    // Prove the whole closed interval. Point evaluations can refute a claim,
    // never prove one. Only split ambiguous comparisons, not unsupported SVG.
    fn time_interval(
        &mut self,
        name: &str,
        body: &Term,
        vars: &mut Vars,
        span: Range,
        depth: usize,
        closed: bool,
    ) -> Check<Val> {
        if depth == 0 {
            self.trace.sampled = None;
        }
        self.trace.peak_time = None;
        self.trace.intervals += 1;
        if self.trace.intervals > 4096 {
            return Err("SVG interval budget exceeded".into());
        }
        self.trace.span = Some((span.clone(), depth));
        self.trace.comparison = None;
        self.charge(64)?;
        vars.insert(name.to_owned(), Val::N(span.clone()));
        let result = self.value(body, vars).and_then(|v| v.truth());
        match &result {
            Ok(true) => return Ok(Val::Bool(true)),
            Err(e) if e != "Bounds overlap" => return Err(e.clone()),
            _ => (),
        }
        let mid = (&span.lo + &span.hi) / int(2);
        // A repeat can reset only at a closed endpoint. Test the original
        // boundaries once, then each newly introduced midpoint once.
        let mut probes = vec![mid.clone()];
        if depth == 0 {
            probes.push(span.lo.clone());
            if closed {
                probes.push(span.hi.clone())
            }
        }
        // Replay the exact peak of the relative trajectory. This is only a
        // candidate, as a knot can also be the left limit of a reset.
        if let Some(t) = self
            .trace
            .peak_time
            .take()
            .filter(|t| t > &span.lo && t < &span.hi && *t != mid)
        {
            probes.insert(0, t);
        }
        let enclosure = self.trace.comparison.take();
        for probe in probes {
            self.trace.probes += 1;
            self.detail = Json::Null;
            vars.insert(name.to_owned(), num(probe.clone()));
            self.trace.probing = Some(probe.clone());
            let replay = self.value(body, vars).and_then(|v| v.truth());
            self.trace.probing = None;
            match replay {
                Ok(false) => {
                    self.witness[name] = vars[name].json();
                    return Ok(Val::Bool(false));
                }
                Err(e) if e != "Bounds overlap" => {
                    self.trace.comparison = enclosure;
                    return Err(e);
                }
                _ => {}
            }
        }
        self.trace.comparison = enclosure;
        self.detail = Json::Null;
        if depth >= super::diagnostic::MAX_SUBDIVISION || span.lo == span.hi {
            return Err("Bounds overlap at SVG time resolution".into());
        }
        let left = self.time_interval(
            name,
            body,
            vars,
            Range {
                lo: span.lo,
                hi: mid.clone(),
            },
            depth + 1,
            closed,
        )?;
        if !left.truth()? {
            return Ok(left);
        }
        self.time_interval(
            name,
            body,
            vars,
            Range {
                lo: mid,
                hi: span.hi,
            },
            depth + 1,
            closed,
        )
    }

    fn charge(&mut self, n: usize) -> Check<()> {
        *self.fuel = self
            .fuel
            .checked_sub(n)
            .ok_or("Verification budget exceeded")?;
        Ok(())
    }
    fn value(&mut self, t: &Term, local: &Vars) -> Check<Val> {
        self.charge(1)?;
        if self.depth >= 96 {
            return Err("Verification call depth exceeded".into());
        }
        self.depth += 1;
        let r = stacker::maybe_grow(128 * 1024, 2 * 1024 * 1024, || self.inner(t, local));
        self.depth -= 1;
        r
    }
    fn inner(&mut self, t: &Term, local: &Vars) -> Check<Val> {
        match t {
            Term::Guard(d, body) => {
                let v = self.value(body, local)?;
                if let Val::Linear(_) = v {
                    if d.kind != "ℝ" {
                        return Err("Expected a real domain".into());
                    }
                    if let Some((a, l, b, h)) = d.bounds {
                        if !self.compare(&real(a), if l { "≤" } else { "<" }, &v)?
                            || !self.compare(&v, if h { "≤" } else { "<" }, &real(b))?
                        {
                            return Err(format!("Cannot establish domain {}", d.label()));
                        }
                    }
                    return Ok(v);
                }
                let single = |v: &Val| v.range().map(|n| n.fits(d, false));
                let ok = match &v {
                    Val::Vector(xs) => {
                        d.dim() == xs.len()
                            && d.dim() != 0
                            && xs.iter().all(|x| single(x).unwrap_or(false))
                    }
                    _ => d.dim() == 0 && single(&v)?,
                };
                if !ok {
                    if self.replay && v.exact().is_ok() {
                        self.detail = json!({"invalid_domain":d.label(),"actual":v.json()});
                        return Err("Domain violation".into());
                    }
                    return Err(format!("Cannot establish domain {}", d.label()));
                }
                Ok(v)
            }
            Term::Number(s) => Ok(num(decimal(&s.replace('_', ""))?)),
            Term::String(s) => Ok(Val::Text(s.clone())),
            Term::Name(s) => {
                if let Some(v) = local.get(s).or_else(|| self.globals.get(s)) {
                    return Ok(v.clone());
                }
                if s == "π" {
                    return Ok(Val::N(Range {
                        lo: int(333) / int(106),
                        hi: int(355) / int(113),
                    }));
                }
                if s == "true" || s == "false" {
                    return Ok(Val::Bool(s == "true"));
                }
                if self.scope == Scope::Ideal {
                    if let Some(Definition::Const { value, scalar_only }) = self.defs.get(s) {
                        let result = self.value(value, &Vars::new())?;
                        if *scalar_only && matches!(result, Val::Vector(_)) {
                            return Err(format!("Cannot rule out writes to array {s}"));
                        }
                        return Ok(result);
                    }
                }
                if self.scope == Scope::Artifact {
                    if let Some(v) = self
                        .vm
                        .unwrap()
                        .verification
                        .arrays
                        .get(s)
                        .filter(|v| v.len() <= 4)
                    {
                        return Ok(Val::Vector(v.iter().copied().map(real).collect()));
                    }
                }
                if self.scope == Scope::Instance {
                    let vm = self.vm.unwrap();
                    if vm.verification.arrays.contains_key(s) {
                        return Ok(Val::Array(s.clone()));
                    }
                    match s.as_str() {
                        "svg.unresolved" if !vm.opaque => return Ok(n(vm.pending.len())),
                        "svg.duplicateIds" if !vm.opaque => return Ok(n(vm.duplicates.len())),
                        "audio.eventCount" => return Ok(n(vm.audio.events.len())),
                        "preClipPeak" | "mix.preClipPeak" | "mix.clippedFrames"
                        | "mix.peakFrame" | "mix.peakChannel" | "mix.frames" => {
                            if vm.options.svg_only {
                                return Err("No mix in SVG-only mode".into());
                            }
                            return Ok(match s.as_str() {
                                "mix.peakFrame" => n(vm.audio.peak_position / 2),
                                "mix.peakChannel" => n(vm.audio.peak_position % 2),
                                "mix.clippedFrames" => n(vm.audio.clipped_frames),
                                "mix.frames" => n(vm.audio.pcm.len() / 8),
                                _ => {
                                    self.observed_peak = true;
                                    real(vm.audio.peak)
                                }
                            });
                        }
                        _ => {}
                    }
                }
                if self.scope == Scope::Artifact && s == "svg.viewport" {
                    return Ok(Val::Set(self.evidence.points()?.viewport()?));
                }
                if self.scope == Scope::Artifact && s.starts_with("wav.") {
                    let wav = self.evidence.wav()?;
                    return match s.as_str() {
                        "wav.channels" => Ok(n(2)),
                        "wav.frames" => Ok(n(wav.frames)),
                        "wav.sampleRate" => Ok(n(wav.rate as usize)),
                        "wav.peak" => Ok(num(int(wav.peak) / int(32768))),
                        "wav.duration" => Ok(num(int(wav.frames) / int(wav.rate))),
                        _ => Err(format!("Unknown WAV field {s}")),
                    };
                }
                Err(format!("No verified value for {s}"))
            }
            Term::Quantify(all, names, set, body) => self.quantify(*all, names, set, body, local),
            Term::Chain(ops, args) => {
                let mut previous = None;
                for (op, pair) in ops.iter().zip(args.windows(2)) {
                    if self.scope == Scope::Artifact {
                        let (lhs, cmp, rhs) = geometry::ordered(&pair[0], op, &pair[1]);
                        if matches!(cmp, "=" | "==" | "≠" | "!=") {
                            if let Some(result) = self.anchor_distance(pair, local) {
                                let d = result?;
                                if !d.range()?.compare(cmp, &Range::point(int(0)))? {
                                    self.detail =
                                        json!({"distance":d.json(),"operator":cmp,"right":0});
                                    return Ok(Val::Bool(false));
                                }
                                previous = None;
                                continue;
                            }
                        }
                        let result = if let Some(expr) = self.disk_relation(lhs, cmp, rhs, local)? {
                            Some(self.value(&expr, local)?.truth()?)
                        } else if matches!(cmp, "=" | "==" | "≠" | "!=")
                            && matches!(rhs,Term::Apply(s,_) if s=="@empty")
                            && matches!(lhs,Term::Apply(s,_) if s=="∩")
                        {
                            let Term::Apply(_, items) = lhs else {
                                unreachable!()
                            };
                            match self.relative_regions(items, local)? {
                                Some([a, b]) => Some(a.combine("∩", &b).compare(
                                    cmp,
                                    &Region::empty(),
                                    self.fuel,
                                )?),
                                None => None,
                            }
                        } else if let Some(v) = self.object_comparison(lhs, cmp, rhs, local)? {
                            Some(v)
                        } else {
                            self.center_bound(lhs, cmp, rhs, local)?
                        };
                        match result {
                            Some(false) => return Ok(Val::Bool(false)),
                            Some(true) => {
                                previous = None;
                                continue;
                            }
                            None => (),
                        }
                    }
                    let a = match previous {
                        Some(value) => value,
                        None => self.value(&pair[0], local)?,
                    };
                    let b = self.value(&pair[1], local)?;
                    let length = |t: &Term| matches!(t,Term::Apply(k,_) if k=="dist"||k=="norm");
                    // Report the very operands used by the comparison, including
                    // the viewport conversion for mixed user-space and px terms.
                    let pixels = match (&a, &b) {
                        (Val::N(x), Val::Pixels(y))
                            if self.scope == Scope::Artifact && length(&pair[0]) =>
                        {
                            Some((
                                x.op("*", &Range::point(self.evidence.points()?.scale()?))?,
                                y.clone(),
                            ))
                        }
                        (Val::Pixels(x), Val::N(y))
                            if self.scope == Scope::Artifact && length(&pair[1]) =>
                        {
                            Some((
                                x.clone(),
                                y.op("*", &Range::point(self.evidence.points()?.scale()?))?,
                            ))
                        }
                        _ => None,
                    };
                    let verdict = if let Some((x, y)) = &pixels {
                        self.detail = Json::Null;
                        x.compare(op, y)
                    } else {
                        self.compare(&a, op, &b)
                    };
                    if self.depth == 2
                        && self.trace.probing.is_none()
                        && matches!(verdict, Ok(true))
                    {
                        self.coverage.accepted(&a, &b, pixels.as_ref());
                    }
                    if self.trace.probing.is_some() && ops.len() == 1 {
                        if let Val::N(v) = &a {
                            if length(&pair[0]) {
                                self.trace.observe(op, v);
                            }
                        }
                        if let Val::N(v) = &b {
                            if length(&pair[1]) && !length(&pair[0]) {
                                self.trace
                                    .observe(geometry::ordered(&pair[0], op, &pair[1]).1, v);
                            }
                        }
                    }
                    if (self.trace.span.is_some() || verdict.is_err())
                        && !matches!(verdict, Ok(true))
                    {
                        if let Some((x, y)) = &pixels {
                            self.trace.comparison = Some((x.clone(), op.clone(), y.clone()));
                        } else if let (Val::N(x), Val::N(y)) = (&a, &b) {
                            self.trace.comparison = Some((x.clone(), op.clone(), y.clone()));
                        }
                    }
                    if !verdict? {
                        if let Some((x, y)) = pixels {
                            self.detail = json!({"left":x.describe(),"operator":op,"right":y.describe(),"unit":"px"});
                            super::diagnostic::scalar_failure(&mut self.detail, &x, &y);
                        } else if self.detail.is_null() {
                            self.detail = json!({"left":a.json(),"operator":op,"right":b.json()});
                            if let (Val::N(x), Val::N(y)) = (&a, &b) {
                                super::diagnostic::scalar_failure(&mut self.detail, x, y);
                            }
                        }
                        return Ok(Val::Bool(false));
                    }
                    previous = Some(b);
                }
                Ok(Val::Bool(true))
            }
            Term::Apply(op, args) => {
                if self.scope == Scope::Artifact {
                    if matches!(op.as_str(), "@start" | "@end" | "@leftStart" | "@leftEnd") {
                        let (id, t, _) = self.anchor(args, local)?;
                        let p = self.evidence.points()?.endpoint_at(
                            &id,
                            op,
                            &t,
                            self.fuel,
                            &mut self.trace,
                        )?;
                        return Ok(Val::Vector(p.into_iter().map(Val::N).collect()));
                    }
                    if op == "@leftPoint" {
                        let (id, t, p) = self.anchor(args, local)?;
                        let point = self.evidence.points()?.left_point(
                            &id,
                            &t,
                            p,
                            self.fuel,
                            &mut self.trace,
                        )?;
                        return Ok(Val::Vector(point.into_iter().map(Val::N).collect()));
                    }
                    if op == "svg.point" {
                        let (id, t, p) = self.anchor(args, local)?;
                        let point = self.evidence.points()?.point(
                            &id,
                            &t,
                            p,
                            self.fuel,
                            &mut self.trace,
                        )?;
                        return Ok(Val::Vector(point.into_iter().map(Val::N).collect()));
                    }
                    let pair = coverage::distance_terms(op, args);
                    if op == "dist" {
                        if let Some([a, b]) = self.relative_regions(args, local)? {
                            return Ok(Val::N(a.distance(&b, self.fuel)?));
                        }
                    }
                    if let Some(result) = pair.and_then(|xs| self.anchor_distance(xs, local)) {
                        return result;
                    }
                }
                if op == "trajectoryError" && self.scope == Scope::Artifact {
                    let [id, Term::Name(function), prefix @ ..] = args.as_slice() else {
                        return Err("Expected trajectoryError(id, function, ...args)".into());
                    };
                    let Val::Text(id) = self.value(id, local)? else {
                        return Err("Expected circle ID".into());
                    };
                    let args = prefix
                        .iter()
                        .map(|t| self.value(t, local)?.exact().cloned())
                        .collect::<Check<_>>()?;
                    return Ok(Val::Reference(super::trajectory::Reference {
                        id,
                        function: function.clone(),
                        args,
                    }));
                }
                if op == "?" {
                    let decision = self.value(&args[0], local)?.truth()?;
                    return self.value(&args[if decision { 1 } else { 2 }], local);
                }
                if matches!(op.as_str(), "∧" | "&&" | "∨" | "||" | "→" | "↔") {
                    let a = self.value(&args[0], local)?.truth()?;
                    let b = || self.value(&args[1], local)?.truth();
                    let mut b = b;
                    return Ok(Val::Bool(match op.as_str() {
                        "∧" | "&&" => a && b()?,
                        "∨" | "||" => a || b()?,
                        "→" => !a || b()?,
                        _ => a == b()?,
                    }));
                }
                let values = args
                    .iter()
                    .map(|x| self.value(x, local))
                    .collect::<Check<Vec<_>>>()?;
                if self.replay {
                    let invalid = match (op.as_str(), values.as_slice()) {
                        ("/", [_, v]) if v.exact().is_ok_and(Q::is_zero) => {
                            Some("division by zero")
                        }
                        ("sqrt", [v]) if v.range().is_ok_and(|x| x.hi < Q::zero()) => {
                            Some("negative square root")
                        }
                        ("[]", [Val::Vector(xs), i])
                            if i.exact().is_ok() && !i.index().is_ok_and(|n| n < xs.len()) =>
                        {
                            Some("index outside vector")
                        }
                        _ => None,
                    };
                    if let Some(fault) = invalid {
                        self.detail = json!({"undefined":fault,"arguments":values.iter().map(Val::json).collect::<Vec<_>>()});
                        return Err("Undefined operation".into());
                    }
                }
                self.apply(op, &values)
            }
        }
    }
    fn compare(&mut self, a: &Val, op: &str, b: &Val) -> Check<bool> {
        self.detail = Json::Null;
        match (a, b) {
            (Val::Set(x), Val::Set(y)) => x.compare(op, y, self.fuel),
            (Val::Vector(p), Val::Set(y)) if matches!(op, "∈" | "∉") => {
                let [x, z] = p.as_slice() else {
                    return Err("Expected a 2D point".into());
                };
                Ok(y.has([x.range()?.clone(), z.range()?.clone()], self.fuel)? == (op == "∈"))
            }
            (Val::Linear(_), _) | (_, Val::Linear(_)) => self
                .solver
                .as_mut()
                .ok_or("No affine context")?
                .compare(&a.affine()?, op, &b.affine()?, self.fuel),
            (Val::Reference(r), Val::N(e) | Val::Pixels(e)) if matches!(op, "≤" | "<=") => {
                let scene = self.evidence.circles()?;
                let (w, proof) = super::trajectory::check(
                    self.vm.unwrap(),
                    r,
                    scene.get(&r.id)?,
                    &scene.scale,
                    e.singleton()?,
                    self.fuel,
                )?;
                if let Some(detail) = w {
                    self.detail = detail;
                    return Ok(false);
                }
                if self.bounds.len() < 64 {
                    self.bounds.push(proof)
                }
                Ok(true)
            }
            (Val::Center(id, time, target), Val::N(e) | Val::Pixels(e))
                if matches!(op, "≤" | "<=") =>
            {
                let e = e.singleton()?;
                if e < &Q::zero() {
                    return Err("Negative tolerance".into());
                }
                let sample = self.evidence.circles()?.offset(id, time, target, false)?;
                self.compare_center(id, sample, op, e)
            }
            (Val::Radial(id, r), Val::N(e) | Val::Pixels(e)) if matches!(op, "≤" | "<=") => {
                let s = self.evidence.circles()?;
                self.charge(64 * s.segments(id)?)?;
                let range = s.distances(id, None)?;
                let observed = range
                    .approx_radial_error(r)
                    .zip(s.scale.to_f64())
                    .map(|(a, b)| a * b);
                if let Some(x) = observed {
                    self.max_radial_error = Some(self.max_radial_error.map_or(x, |old| old.max(x)));
                }
                if let Some(p) = range.radial(r, &(e.singleton()? / &s.scale))? {
                    self.detail = artifact::evidence(&p);
                    self.detail["object"] = json!(id);
                    self.detail["radius"] = json!(show(r));
                    self.detail["scale"] = json!(s.scale.to_string());
                    let deviation =
                        p.0.to_f64()
                            .zip(r.to_f64())
                            .zip(s.scale.to_f64())
                            .map(|((d, r), scale)| (d.sqrt() - r).abs() * scale);
                    self.detail["deviation_px_approx"] = json!(deviation);
                    self.detail["limit"] = json!(e.describe());
                    return Ok(false);
                }
                Ok(true)
            }
            (Val::Bool(x), Val::Bool(y)) => equality(op, x == y),
            (Val::Text(x), Val::Text(y)) => equality(op, x == y),
            (Val::Vector(x), Val::Vector(y)) => {
                // JS strict equality compares references. The mathematical
                // vector model has components but no allocation identity.
                if matches!(op, "===" | "!==") {
                    return Err("Cannot establish array reference identity".into());
                }
                let mut same = x.len() == y.len();
                for (p, q) in x.iter().zip(y) {
                    same &= self.compare(p, "=", q)?;
                }
                equality(op, same)
            }
            _ => a.range()?.compare(op, b.range()?),
        }
    }
    fn apply(&mut self, op: &str, args: &[Val]) -> Check<Val> {
        use Val::*;
        let op = match op {
            JS_ADD | JS_SUB if !args.iter().all(|v| matches!(v, N(_) | Linear(_))) => {
                return Err("Cannot prove JavaScript coercion of nonnumeric operands".into());
            }
            JS_ADD => "+",
            JS_SUB => "-",
            _ => op,
        };
        match (op, args) {
            ("@empty", []) if self.scope == Scope::Artifact => Ok(Set(Region::empty())),
            ("@visible" | "@leftVisible", [Text(id), time]) if self.scope == Scope::Artifact => {
                self.trace.object(id);
                Ok(Set(self.evidence.points()?.visible(
                    id,
                    time.range()?,
                    op == "@leftVisible",
                    self.fuel,
                    &mut self.trace,
                )?))
            }
            ("@disk" | "@leftDisk" | "@painted" | "@leftPainted", [Text(id), time])
                if self.scope == Scope::Artifact =>
            {
                self.trace.object(id);
                Ok(Set(self.evidence.points()?.region(
                    id,
                    op,
                    time.range()?,
                    0,
                    self.fuel,
                )?))
            }
            ("∪" | "∖" | "∩", [Set(a), Set(b)]) => Ok(Set(a.combine(op, b))),
            ("ᶜ", [Set(a)]) => Ok(Set(a.combine(op, a))),
            ("area", [Set(a)]) => Ok(N(a.area(self.fuel)?)),
            ("dist", [a, b]) if self.scope == Scope::Artifact => {
                Ok(N(a.region()?.distance(&b.region()?, self.fuel)?))
            }
            ("@defined", [_]) => Ok(Bool(true)),
            (".ℝ", [Linear(_)]) => Ok(Bool(true)),
            ("+", [Linear(_)]) => Ok(args[0].clone()),
            ("-" | "−", [Linear(a)]) => Ok(Val::linear(a.scale(&int(-1))?)),
            ("abs" | "norm", [x @ Linear(a)]) => {
                if self.compare(x, "<", &n(0))? {
                    Ok(Val::linear(a.scale(&int(-1))?))
                } else {
                    Ok(x.clone())
                }
            }
            ("min" | "max", [a, b]) if matches!(a, Linear(_)) || matches!(b, Linear(_)) => Ok(
                if self.compare(a, if op == "min" { "<" } else { ">" }, b)? {
                    a.clone()
                } else {
                    b.clone()
                },
            ),
            ("+" | "-" | "−" | "*" | "×" | "·" | "/", [a, b])
                if matches!(a, Linear(_)) || matches!(b, Linear(_)) =>
            {
                if op == "/" && matches!(b, Linear(_)) && self.compare(b, "=", &n(0))? {
                    return Err("Divisor can be zero".into());
                }
                Ok(Val::linear(a.affine()?.op(op, &b.affine()?)?))
            }
            (".ℝ", [N(_)]) => Ok(Bool(true)),
            (".ℕ" | ".ℤ", [N(a)]) => {
                let v = a.singleton()?;
                let lower = if op == ".ℕ" {
                    Q::zero()
                } else {
                    int(-9007199254740991i64)
                };
                Ok(Bool(
                    v.is_integer() && v >= &lower && v <= &int(9007199254740991i64),
                ))
            }
            ("¬" | "!", [a]) => Ok(Bool(!a.truth()?)),
            ("+", [N(_)]) => Ok(args[0].clone()),
            ("−" | "-", [N(a)]) => Ok(N(a.op("*", &Range::point(int(-1)))?)),
            ("sin" | "cos", [N(a)]) if self.scope == Scope::Ideal => {
                self.charge(16)?;
                if a.lo.is_zero() && a.hi.is_zero() {
                    return Ok(n(usize::from(op == "cos")));
                }
                if &a.hi - &a.lo >= int(2) {
                    return Ok(N(Range {
                        lo: int(-1),
                        hi: int(1),
                    }));
                }
                let (sin, cos) = super::trajectory::sincos(a)?;
                Ok(N(if op == "sin" { sin } else { cos }))
            }
            ("sqrt", [N(a)]) => Ok(N(a.sqrt()?)),
            ("abs" | "norm", [N(a)]) => Ok(N(a.abs())),
            ("norm", [Vector(xs)]) => {
                let mut q = Range::point(Q::zero());
                for x in xs {
                    q = q.op("+", &x.range()?.op("^", &Range::point(int(2)))?)?;
                }
                Ok(N(q.sqrt()?))
            }
            ("vector", xs)
                if xs.len() <= 64 && xs.iter().all(|x| matches!(x, N(_) | Linear(_))) =>
            {
                Ok(Vector(xs.to_vec()))
            }
            ("[]", [Vector(xs), i]) => xs
                .get(i.index()?)
                .cloned()
                .ok_or_else(|| "Vector index outside range".into()),
            // Keep CSS pixels distinct until a geometry operation knows the viewport.
            ("px", [N(n)]) if self.scope == Scope::Artifact => Ok(Pixels(n.clone())),
            ("px" | "s" | "hz", [N(_)]) => Ok(args[0].clone()),
            ("ms", [N(a)]) => Ok(N(a.op("/", &Range::point(int(1000)))?)),
            ("min" | "max", [N(a), N(b)]) => {
                let f = |x: Q, y: Q| if op == "min" { x.min(y) } else { x.max(y) };
                Ok(N(Range {
                    lo: f(a.lo.clone(), b.lo.clone()),
                    hi: f(a.hi.clone(), b.hi.clone()),
                }))
            }
            ("+", [Text(prefix), i]) if prefix.len() <= 128 => {
                Ok(Text(format!("{prefix}{}", i.index()?)))
            }
            ("[]", [Array(key), i]) if self.scope == Scope::Instance => {
                let data = &self.vm.unwrap().verification.arrays[key];
                Ok(real(
                    *data.get(i.index()?).ok_or("Array index outside range")?,
                ))
            }
            ("svg.has" | "svg.count", [Text(name)]) if self.scope == Scope::Instance => {
                let vm = self.vm.unwrap();
                if vm.opaque {
                    return Err("No structured SVG".into());
                }
                let mut stack: Vec<_> = vm.nodes.iter().collect();
                let mut count = 0;
                while let Some(node) = stack.pop() {
                    self.charge(1)?;
                    if node.namespace == crate::svg::SVG
                        && (if op == "svg.has" {
                            node.attrs.get("id") == Some(name)
                        } else {
                            node.name == *name
                        })
                    {
                        count += 1;
                    }
                    stack.extend(&node.children);
                }
                Ok(if op == "svg.has" {
                    Bool(count == 1)
                } else {
                    n(count)
                })
            }
            ("wav.sample", [frame, channel]) if self.scope == Scope::Artifact => {
                let (i, c) = (frame.index()?, channel.index()?);
                let wav = self.evidence.wav()?;
                if i >= wav.frames || c >= 2 {
                    return Err("WAV sample outside frame or channel range".into());
                }
                let offset = 44 + i * 4 + c * 2;
                let bytes = self.evidence.wav.ok_or("Missing WAV")?;
                let value = i16::from_le_bytes([bytes[offset], bytes[offset + 1]]);
                Ok(num(int(value) / int(32768)))
            }
            ("event", [i]) if self.scope == Scope::Instance => Ok(Event(i.index()?)),
            (field, [Event(i)]) if self.scope == Scope::Instance => {
                let e = self
                    .vm
                    .unwrap()
                    .audio
                    .events
                    .get(*i)
                    .ok_or("Event index outside the schedule")?;
                Ok(n(match field {
                    ".endFrame" => e.start + e.frames,
                    ".selected" => {
                        let tracks = &self.vm.unwrap().options.tracks;
                        return Ok(Bool(tracks.is_empty() || tracks.contains(&e.track)));
                    }
                    ".track" => e.track,
                    ".startFrame" => e.start,
                    ".frames" => e.frames,
                    _ => return Err(format!("Unsupported event field {field}")),
                }))
            }
            ("@gap", [Pixels(n)]) if n.singleton()? >= &Q::zero() => {
                Ok(num(n.singleton()? / &self.evidence.circles()?.scale))
            }
            ("@gap", [n]) if n.exact()? >= &Q::zero() => Ok(n.clone()),
            ("@radius" | "@leftRadius", [Text(id), times @ ..])
                if self.scope == Scope::Artifact =>
            {
                // The radius is constant, so an entire valid time interval is sufficient.
                if let [time] = times {
                    let start = &time.range()?.lo;
                    if start < &Q::zero() || (op == "@leftRadius" && start.is_zero()) {
                        return Err(
                            "Expected a nonnegative timestamp and a positive left limit".into()
                        );
                    }
                }
                Ok(num(self.evidence.circles()?.get(id)?.r.clone()))
            }
            ("@speedCenter" | "@leftSpeedCenter", [Text(id), time])
                if self.scope == Scope::Artifact =>
            {
                let (v, _) = self
                    .evidence
                    .circles()?
                    .get(id)?
                    .velocity(time.exact()?, op == "@leftSpeedCenter")?;
                Ok(Vector(v.into_iter().map(num).collect()))
            }
            ("@center" | "@leftCenter", [Text(id), time]) if self.scope == Scope::Artifact => {
                let (p, _) = self
                    .evidence
                    .circles()?
                    .get(id)?
                    .at(time.exact()?, op == "@leftCenter")?;
                Ok(Vector(p.into_iter().map(num).collect()))
            }
            ("centerError", [Text(id), t, x, y]) if self.scope == Scope::Artifact => Ok(Center(
                id.clone(),
                t.exact()?.clone(),
                [x.exact()?.clone(), y.exact()?.clone()],
            )),
            ("frameError", [t, fps]) => {
                let (t, rate) = (t.exact()?, fps.exact()?);
                if t < &Q::zero() || rate <= &Q::zero() {
                    return Err("Expected nonnegative time and positive frame rate".into());
                }
                let offset = (t * rate).fract();
                Ok(num(offset.clone().min(int(1) - offset) / rate))
            }
            ("radialError", [Text(id), r]) if self.scope == Scope::Artifact => {
                Ok(Radial(id.clone(), r.exact()?.clone()))
            }
            ("separated", [Text(a), Text(b), rest @ ..])
                if rest.len() <= 1 && self.scope == Scope::Artifact =>
            {
                let s = self.evidence.circles()?;
                self.charge(64 * s.segments(a)?.max(s.segments(b)?))?;
                let range = s.distances(a, Some(b))?;
                let gap = rest
                    .first()
                    .map(Val::exact)
                    .transpose()?
                    .cloned()
                    .unwrap_or_default();
                if let Some(p) = range.collision(&gap)? {
                    self.detail = artifact::evidence(&p);
                    self.detail["objects"] = json!([a, b]);
                    return Ok(Bool(false));
                }
                Ok(Bool(true))
            }
            ("+" | "-" | "−", [Vector(a), Vector(b)]) if a.len() == b.len() => {
                let v = a
                    .iter()
                    .zip(b)
                    .map(|(x, y)| Ok(N(x.range()?.op(op, y.range()?)?)))
                    .collect::<Check<_>>()?;
                Ok(Vector(v))
            }
            ("+" | "-" | "−" | "*" | "×" | "·" | "/" | "%" | "^" | "**", [N(a), N(b)]) => {
                Ok(N(a.op(op, b)?))
            }
            _ if args.iter().any(|v| matches!(v, Pixels(_))) => {
                Err("Use px(...) as a geometry bound and put arithmetic inside px(...)".into())
            }
            _ => {
                if self.scope == Scope::Ideal {
                    if let Some(Definition::Function {
                        params,
                        locals,
                        body,
                    }) = self.defs.get(op)
                    {
                        if params.len() != args.len() {
                            return Err(format!("Wrong arity for {op}"));
                        }
                        let mut env = params.iter().cloned().zip(args.iter().cloned()).collect();
                        for (k, v) in locals {
                            let value = self.value(v, &env)?;
                            env.insert(k.clone(), value);
                        }
                        return self.value(body, &env);
                    }
                }
                Err(format!("Unsupported operation {op} in this scope"))
            }
        }
    }
    fn quantify(
        &mut self,
        all: bool,
        names: &[String],
        set: &Set,
        body: &Term,
        local: &Vars,
    ) -> Check<Val> {
        if names.len() > 8
            || names
                .iter()
                .any(|k| local.contains_key(k) || self.globals.contains_key(k))
            || names
                .iter()
                .enumerate()
                .any(|(i, k)| names[..i].contains(k))
        {
            return Err(
                "Quantified variables must be distinct and fresh (at most eight per group)".into(),
            );
        }
        if let Term::Apply(op, items) = body {
            if all && op == "@all" {
                for (index, item) in items.iter().enumerate() {
                    self.trace.condition = Some(index);
                    self.trace.state = None;
                    self.trace.visible = false;
                    self.trace.blocked_element = None;
                    self.trace.comparison = None;
                    self.trace.sampled = None;
                    self.trace.objects.clear();
                    if !self.quantify(all, names, set, item, local)?.truth()? {
                        return Ok(Val::Bool(false));
                    }
                }
                self.trace.condition = None;
                return Ok(Val::Bool(true));
            }
        }
        // Prove each independent finite instance over the entire time interval.
        // Only interchange universal binders if neither bound captures the other.
        fn independent(t: &Term, names: &[String]) -> bool {
            match t {
                Term::Name(n) => !names.contains(n),
                Term::Number(_) | Term::String(_) => true,
                Term::Apply(_, args) => args.iter().all(|v| independent(v, names)),
                _ => false,
            }
        }

        if all && self.scope == Scope::Artifact && names == ["t"] {
            if let (
                Set::Range(lo, _, hi, _),
                Term::Quantify(true, indices, domain @ Set::Fin(n), inner),
            ) = (set, body)
            {
                if !indices.contains(&names[0])
                    && independent(n, names)
                    && independent(lo, indices)
                    && independent(hi, indices)
                {
                    let cycle = Term::Quantify(true, names.to_vec(), set.clone(), inner.clone());
                    return self.quantify(true, indices, domain, &cycle, local);
                }
            }
        }
        let mut vars = local.clone();
        let finite = match set {
            Set::Integers { first, count } => Some((*first, *count)),
            Set::Fin(expr) => {
                let n = self.value(expr, local)?.index()?;
                if n == 0 {
                    return Ok(Val::Bool(all));
                }
                Some((0, n))
            }
            Set::Range(a, l, b, r) => {
                let a = self.value(a, local)?.range()?.clone();
                let b = self.value(b, local)?.range()?.clone();
                if a.hi > b.lo || a.hi == b.lo && !(*l && *r) {
                    return Err("Cannot establish a nonempty interval".into());
                }
                // Keep t in scope for time-independent bounds such as @a(t).r.
                for name in names {
                    vars.insert(
                        name.clone(),
                        Val::N(Range {
                            lo: a.lo.clone(),
                            hi: b.hi.clone(),
                        }),
                    );
                }
                if all
                    && self.scope == Scope::Artifact
                    && names.len() == 1
                    && *l
                    && a.lo.is_zero()
                    && a.hi.is_zero()
                    && b.lo == b.hi
                    && b.lo > Q::zero()
                {
                    if let Some(result) = self.circle_cycle(&names[0], &b.lo, *r, body, &vars)? {
                        return Ok(Val::Bool(result));
                    }
                }
                if all
                    && self.scope == Scope::Artifact
                    && names.len() == 1
                    && *l
                    && a.lo == a.hi
                    && b.lo == b.hi
                    && uses_point(body)
                {
                    let record =
                        self.depth == 1 && names == ["t"] && self.coverage.checks.len() < 64;
                    let started = self.trace.intervals;
                    if record {
                        self.coverage.begin(body);
                    }
                    let result = self.time_interval(
                        &names[0],
                        body,
                        &mut vars,
                        Range { lo: a.lo, hi: b.hi },
                        0,
                        *r,
                    );
                    if record && matches!(result, Ok(Val::Bool(true))) {
                        self.coverage.finish(json!({
                            "kind":"interval", "condition": self.trace.condition,
                            "start":super::diagnostic::exact(&a.hi), "end":super::diagnostic::exact(&b.lo),
                            "end_inclusive":r, "intervals":self.trace.intervals-started,
                            "objects": self.trace.objects
                        }));
                    }
                    if result.is_ok() {
                        self.trace.span = None;
                    }
                    return result;
                }
                None
            }
        };
        let mut indices = vec![0usize; names.len()];
        loop {
            if let Some((first, _)) = finite {
                for (k, &i) in names.iter().zip(&indices) {
                    vars.insert(k.clone(), num(int(i128::from(first) + i as i128)));
                }
            }
            let value = match self.value(body, &vars).and_then(|v| v.truth()) {
                Ok(v) => v,
                Err(err) => {
                    if self.replay && all {
                        for name in names {
                            self.witness[name] = vars[name].json()
                        }
                    }
                    return Err(err);
                }
            };
            if value != all {
                if all {
                    for name in names {
                        self.witness[name] = vars[name].json();
                    }
                }
                return Ok(Val::Bool(value));
            }
            let Some((_, len)) = finite else { break };
            let Some(i) = indices.iter().rposition(|&i| i < len - 1) else {
                break;
            };
            indices[i] += 1;
            indices[i + 1..].fill(0);
        }
        Ok(Val::Bool(all))
    }
    fn slice(&mut self, term: &Term) -> Check<bool> {
        let empty = Vars::new();
        let reason = match self.value(term, &empty).and_then(|v| v.truth()) {
            Ok(answer) => return Ok(answer),
            Err(reason) => reason,
        };
        let target = match term {
            Term::Apply(op, parts)
                if op == "→"
                    && matches!(
                        self.value(&parts[0], &empty).and_then(|v| v.truth()),
                        Ok(true)
                    ) =>
            {
                &parts[1]
            }
            t => t,
        };
        let bounds = self
            .globals
            .iter()
            .filter_map(|(k, v)| v.range().ok().map(|r| (k.clone(), r.clone())))
            .collect();
        if let Some(certificate) = super::algebra::induction(
            target,
            self.defs,
            &bounds,
            &self.vm.unwrap().verification.spec,
            self.fuel,
        ) {
            self.induction = Some(certificate);
            return Ok(true);
        }
        if !super::algebra::proves(target, self.defs, bounds, self.fuel) {
            if *self.fuel == 0 {
                return Err("Verification budget exceeded".into());
            }
            let saved = self.globals.clone();
            if self.counterexample(term)? {
                self.witness["replayed"] = json!(true);
                return Ok(false);
            }
            self.globals = saved;
            self.detail = Json::Null;
            self.witness = Json::Null;
            match self.affine_paths(term) {
                Ok(verdict) => return Ok(verdict),
                Err(_) if *self.fuel == 0 => return Err("Verification budget exceeded".into()),
                Err(_) => return Err(reason),
            }
        }
        self.used_algebra = true;
        Ok(true)
    }

    // Replay branch choices until the finite decision tree is exhausted.
    // Only a solver model that survives the original expression evaluator
    // can produce a counterexample.
    fn affine_paths(&mut self, term: &Term) -> Check<bool> {
        let saved = self.globals.clone();
        let mut pending = vec![vec![]];
        while let Some(choices) = pending.pop() {
            self.charge(1)?;
            if self.paths >= 2048 {
                return Err("Path budget exceeded".into());
            }
            self.paths += 1;
            self.globals.clone_from(&saved);
            self.solver = Some(Solver::default());
            self.solver.as_mut().unwrap().choices = choices;
            let result = self.path(term);
            let mut solver = self.solver.take().unwrap();
            self.globals.clone_from(&saved);
            pending.append(&mut solver.pending);
            if !matches!(result, Ok(true)) {
                let point = solver.model(self.fuel)?.ok_or("Invalid countermodel")?;
                if self.replay_model(term, &point)? {
                    return Ok(false);
                }
                return Err("Inconclusive affine path".into());
            }
        }
        Ok(true)
    }
    fn path(&mut self, term: &Term) -> Check<bool> {
        let spec = &self.vm.unwrap().verification.spec;
        for p in &spec.params {
            if p.domain.kind != "ℝ" {
                continue;
            }
            let Some((lo, l, hi, h)) = p.domain.bounds else {
                continue;
            };
            if lo == hi {
                continue;
            }
            let x = Aff::variable(&p.name);
            self.solver.as_mut().unwrap().bound(
                &x,
                &real(lo).affine()?,
                l,
                &real(hi).affine()?,
                h,
            )?;
            self.globals.insert(p.name.clone(), Val::Linear(x));
        }
        let empty = Vars::new();
        for c in &spec.requires {
            if !self.value(&c.term, &empty)?.truth()? {
                return Ok(true);
            }
        }
        let mut local = Vars::new();
        let mut inner = term;
        while let Term::Quantify(true, names, Set::Range(a, l, b, h), body) = inner {
            let lo = self.value(a, &local)?.affine()?;
            let hi = self.value(b, &local)?.affine()?;
            if !self.solver.as_mut().unwrap().compare(
                &lo,
                if *l && *h { "≤" } else { "<" },
                &hi,
                self.fuel,
            )? {
                return Err("Cannot establish a nonempty interval".into());
            }
            for key in names {
                if self.globals.contains_key(key)
                    || local.contains_key(key)
                    || self.defs.contains_key(key)
                {
                    return Err("Shadowed quantifier".into());
                }
                let x = Aff::variable(key);
                self.solver.as_mut().unwrap().bound(&x, &lo, *l, &hi, *h)?;
                local.insert(key.clone(), Val::Linear(x));
            }
            inner = body;
        }
        if self.solver.as_ref().unwrap().model(self.fuel)?.is_none() {
            return Ok(true);
        }
        self.value(inner, &local)?.truth()
    }
    fn replay_model(&mut self, term: &Term, point: &BTreeMap<String, Q>) -> Check<bool> {
        let spec = &self.vm.unwrap().verification.spec;
        for p in &spec.params {
            if let Some(x) = point.get(&p.name) {
                if !Range::point(x.clone()).fits(&p.domain, false) {
                    return Err("Countermodel violated the input domain".into());
                }
                self.globals.insert(p.name.clone(), num(x.clone()));
            }
            if !self.globals.contains_key(&p.name) {
                self.globals.insert(p.name.clone(), real(p.default));
            }
        }
        let mut local = Vars::new();
        self.witness = Json::Null;
        for c in &spec.requires {
            if !self.value(&c.term, &local)?.truth()? {
                return Ok(false);
            }
        }
        let mut inner = term;
        while let Term::Quantify(true, names, Set::Range(a, l, b, h), body) = inner {
            let (lo, hi) = (self.value(a, &local)?, self.value(b, &local)?);
            for key in names {
                let value = num(point.get(key).ok_or("No quantifier witness")?.clone());
                if !self.compare(&lo, if *l { "≤" } else { "<" }, &value)?
                    || !self.compare(&value, if *h { "≤" } else { "<" }, &hi)?
                {
                    return Ok(false);
                }
                local.insert(key.clone(), value);
            }
            inner = body;
        }
        if self.refutes(inner, &local) {
            for p in &spec.params {
                self.witness[&p.name] = self.globals[&p.name].json()
            }
            for (key, v) in local {
                self.witness[key] = v.json()
            }
            self.witness["exact"] = json!(point
                .iter()
                .map(|(k, q)| (k, q.to_string()))
                .collect::<BTreeMap<_, _>>());
            return Ok(true);
        }
        Ok(false)
    }
    fn refutes(&mut self, term: &Term, env: &Vars) -> bool {
        self.replay = true;
        self.detail = Json::Null;
        let verdict = self.value(term, env).and_then(|v| v.truth());
        self.replay = false;
        matches!(verdict, Ok(false))
            || verdict
                .is_err_and(|e| matches!(e.as_str(), "Undefined operation" | "Domain violation"))
    }
    // A box overlapping both sides of a boundary proves nothing. A point
    // can refute a claim only after replaying every input condition at it.
    fn counterexample(&mut self, term: &Term) -> Check<bool> {
        let spec = &self.vm.unwrap().verification.spec;
        let empty = Vars::new();
        for p in &spec.params {
            if p.domain.kind == "ℝ" || p.domain.bounds.is_none() {
                self.globals.insert(p.name.clone(), real(p.default));
            }
        }
        let failed = |this: &mut Self| -> Check<bool> {
            this.charge(spec.params.len() + 1)?;
            this.witness = Json::Null;
            this.detail = Json::Null;
            for cond in &spec.requires {
                if !matches!(
                    this.value(&cond.term, &empty).and_then(|v| v.truth()),
                    Ok(true)
                ) {
                    return Ok(false);
                }
            }
            if !this.refutes(term, &empty) {
                return Ok(false);
            }
            for p in &spec.params {
                this.witness[&p.name] = this.globals[&p.name].json();
            }
            Ok(true)
        };
        if failed(self)? {
            return Ok(true);
        }
        for p in &spec.params {
            if p.domain.kind != "ℝ" || p.domain.bounds.is_none() {
                continue;
            }
            let (lo, _, hi, _) = p.domain.bounds.unwrap();
            for x in [lo, lo / 2. + hi / 2., hi] {
                if p.domain.accepts(x) {
                    self.globals.insert(p.name.clone(), real(x));
                    if failed(self)? {
                        return Ok(true);
                    }
                }
            }
            self.globals.insert(p.name.clone(), real(p.default));
        }
        Ok(false)
    }
    fn family(&mut self, claim: &Claim) -> Check<bool> {
        if let Term::Apply(op, args) = &claim.term {
            if let ("@unknown", [_, Term::String(reason)]) = (op.as_str(), args.as_slice()) {
                return Err(reason.clone());
            }
        }
        let program = &self.vm.unwrap().verification;
        let spec = &program.spec;
        if let Some(name) = &program.shadowed {
            return Err(format!("Mathematical intrinsic {name} is shadowed"));
        }
        let mut discrete = vec![];
        for p in &spec.params {
            // An unbounded input has no interval. Any expression needing it
            // remains unknown, independent claims can still be proved.
            let Some((lo, l, hi, h)) = p.domain.bounds else {
                self.globals.remove(&p.name);
                continue;
            };
            if p.domain.kind == "ℝ" {
                self.globals.insert(
                    p.name.clone(),
                    Val::N(Range {
                        lo: crate::svg::seconds(lo),
                        hi: crate::svg::seconds(hi),
                    }),
                );
            } else {
                let first =
                    (lo.ceil() + f64::from(!l && lo.fract() == 0.)).max(if p.domain.kind == "ℕ" {
                        0.
                    } else {
                        -9007199254740991.
                    });
                let last = hi.floor() - f64::from(!h && hi.fract() == 0.);
                if last - first > 4096. || first > last || last > 9007199254740991. {
                    return Err(format!(
                        "Integer domain for {} exceeds the enumeration budget",
                        p.name
                    ));
                }
                discrete.push((p.name.clone(), first as i64, last as i64, first as i64));
            }
        }
        let empty = Vars::new();
        loop {
            self.charge(1 + discrete.len())?;
            for (k, _, _, i) in &discrete {
                self.globals.insert(k.clone(), num(int(*i)));
            }
            let mut feasible = Some(true);
            for cond in &spec.requires {
                match self.value(&cond.term, &empty).and_then(|v| v.truth()) {
                    Ok(true) => (),
                    Ok(false) => {
                        feasible = Some(false);
                        break;
                    }
                    Err(_) => feasible = None,
                }
            }
            if feasible != Some(false) {
                self.slices += 1;
                match self.slice(&claim.term) {
                    Ok(true) => (),
                    Ok(false)
                        if !self.witness["exact"].is_null() || self.witness["replayed"] == true =>
                    {
                        return Ok(false)
                    }
                    result => {
                        if self.counterexample(&claim.term)? {
                            return Ok(false);
                        }
                        return Err(result
                            .err()
                            .unwrap_or_else(|| "Could not establish a feasible witness".into()));
                    }
                }
            }
            let Some(i) = discrete.iter().rposition(|(_, _, last, v)| v < last) else {
                break;
            };
            discrete[i].3 += 1;
            for (_, first, _, v) in &mut discrete[i + 1..] {
                *v = *first;
            }
        }
        Ok(true)
    }
}
fn equality(op: &str, eq: bool) -> Check<bool> {
    match op {
        "=" | "==" | "===" => Ok(eq),
        "≠" | "!=" | "!==" => Ok(!eq),
        _ => Err("Expected an equality test".into()),
    }
}
fn bindings(inputs: &BTreeMap<String, f64>, rate: usize) -> Vars {
    let mut vars = Vars::new();
    vars.insert("sampleRate".into(), n(rate));
    for (k, x) in inputs {
        vars.insert(k.clone(), real(*x));
    }
    vars
}
pub(super) fn require(
    claim: &Claim,
    inputs: &BTreeMap<String, f64>,
    rate: usize,
    fuel: &mut usize,
) -> Check<bool> {
    let mut eval = Eval {
        trace: Default::default(),
        coverage: Default::default(),
        scope: Scope::Input,
        vm: None,
        defs: &Definitions::new(),
        globals: bindings(inputs, rate),
        fuel,
        bounds: vec![],
        state_checks: vec![],
        used_algebra: false,
        observed_peak: false,
        induction: None,
        solver: None,
        paths: 0,
        slices: 0,
        replay: false,
        max_radial_error: None,
        depth: 0,
        evidence: &Evidence::new(None, None),
        detail: Json::Null,
        witness: Json::Null,
    };
    eval.value(&claim.term, &Vars::new())?.truth()
}
pub(super) fn verify(vm: &Vm, claim: &Claim, evidence: &Evidence<'_>, fuel: &mut usize) -> Json {
    let state = &vm.verification;
    let mut globals = bindings(&state.inputs, vm.options.sample_rate);
    if claim.scope != Scope::Ideal {
        for (k, v) in &state.values {
            let value = if let Some(n) = v.as_f64() {
                real(n)
            } else if let Some(b) = v.as_bool() {
                Val::Bool(b)
            } else if let Some(s) = v.as_str() {
                Val::Text(s.to_owned())
            } else {
                continue;
            };
            globals.insert(k.clone(), value);
        }
    }
    let mut eval = Eval {
        trace: Default::default(),
        coverage: Default::default(),
        scope: claim.scope,
        vm: Some(vm),
        defs: &state.definitions,
        globals,
        fuel,
        bounds: vec![],
        state_checks: vec![],
        used_algebra: false,
        observed_peak: false,
        induction: None,
        solver: None,
        paths: 0,
        slices: 0,
        replay: false,
        max_radial_error: None,
        depth: 0,
        evidence,
        detail: Json::Null,
        witness: Json::Null,
    };
    let outcome = if claim.scope == Scope::Ideal {
        eval.family(claim)
    } else {
        eval.value(&claim.term, &Vars::new())
            .and_then(|v| v.truth())
    };
    let mut r = json!({"claim":claim.source,"scope":claim.scope,"method":match claim.scope{
        Scope::Ideal=>"rational_enclosure",Scope::Artifact=>"decoded_media",_=>"instance"
    }});
    if let Some(&(at, lo, hi)) = eval.trace.condition.and_then(|i| claim.observations.get(i)) {
        if let Some(text) = claim.source.get(lo..hi) {
            r["condition"] =
                json!({"text":text.trim_end(), "source":vm.sources[vm.file].position(at)});
        }
    }
    if !eval.state_checks.is_empty() {
        r["state_checks"] = json!(eval.state_checks);
    }
    if !eval.bounds.is_empty() {
        r["trajectory_bounds"] = json!(eval.bounds)
    }
    if let Some(error) = eval.max_radial_error {
        r["max_observed_radial_error_px_approx"] = json!(error);
    }
    if eval.used_algebra {
        r["method"] = "rational_enclosure_and_algebra".into();
    }
    if claim.scope == Scope::Ideal {
        r["integer_slices"] = json!(eval.slices);
        if eval.paths > 0 {
            r["affine_paths"] = json!(eval.paths);
            r["method"] = "rational_enclosure_and_linear_elimination".into();
        }
    }
    if let Some(cert) = eval.induction {
        r["method"] = "natural_induction".into();
        r["induction"] = cert;
    }
    match outcome {
        Ok(true) => {
            r["status"] = "proved".into();
            if !eval.coverage.checks.is_empty() {
                r["interval_checks"] = json!(eval.coverage.checks);
            }
        }
        Ok(false) => {
            r["status"] = "counterexample".into();
            if claim.scope == Scope::Instance && eval.observed_peak && !vm.options.svg_only {
                let frame = vm.audio.peak_position / 2;
                let channel = vm.audio.peak_position % 2;
                let events: Vec<_> = vm.audio.events.iter()
                    .filter(|e| vm.options.tracks.is_empty() || vm.options.tracks.contains(&e.track))
                    .filter(|e| (e.start..e.start+e.frames).contains(&frame))
                    .filter(|e| e.channels.is_some_and(|ch| e.pcm[(frame-e.start)*ch+channel%ch]!=0.))
                    .take(32)
                    .map(|e| json!({"index":e.index, "track":e.track, "source":vm.sources[e.file].position(e.at)}))
                    .collect();
                eval.witness["mix"] = json!({
                    "peak":vm.audio.peak,"frame":frame,"channel":channel,"events":events
                });
            }
            if !eval.trace.objects.is_empty() {
                eval.witness["objects"] = json!(eval.trace.objects);
                eval.witness["sources"] = json!(object_sources(vm, &eval.trace.objects));
            }
            if !eval.detail.is_null() {
                eval.witness["comparison"] = eval.detail;
            }
            if !eval.witness.is_null() {
                r["witness"] = eval.witness
            }
        }
        Err(reason) => {
            r["status"] = "unknown".into();
            r["diagnostic"] = eval.trace.unknown(&reason);
            if !eval.trace.objects.is_empty() {
                r["diagnostic"]["sources"] = json!(object_sources(vm, &eval.trace.objects));
            }
            r["reason"] = reason.into();
        }
    }
    r
}

fn object_sources(vm: &Vm, ids: &[String]) -> Vec<Json> {
    let mut origins = vec![];
    let mut nodes = vm.nodes.iter().collect::<Vec<_>>();
    while let Some(node) = nodes.pop() {
        if let Some(id) = node.attrs.get("id").filter(|id| ids.contains(id)) {
            let mut source = vm.sources[node.file].position(node.at);
            source["id"] = json!(id);
            origins.push(source);
        }
        nodes.extend(&node.children);
    }
    origins
}
