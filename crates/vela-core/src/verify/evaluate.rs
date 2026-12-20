use super::{
    artifact,
    ideal::{Definition, Definitions},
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

pub(super) const BUDGET: usize = 2_000_000;
pub(super) struct Evidence<'a> {
    svg: Option<&'a [u8]>,
    wav: Option<&'a [u8]>,
    circles: OnceCell<Check<artifact::Scene>>,
    wave: OnceCell<Check<artifact::Wav>>,
}
impl<'a> Evidence<'a> {
    pub(super) fn new(svg: Option<&'a [u8]>, wav: Option<&'a [u8]>) -> Self {
        Self {
            svg,
            wav,
            circles: OnceCell::new(),
            wave: OnceCell::new(),
        }
    }
    fn circles(&self) -> Check<&artifact::Scene> {
        self.circles
            .get_or_init(|| artifact::Scene::read(self.svg.ok_or("No exported SVG")?))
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
    Bool(bool),
    Text(String),
    Vector(Vec<Val>),
    Event(usize),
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
            Self::N(r) => r.describe().into(),
            Self::Bool(v) => json!(v),
            Self::Text(v) => json!(v),
            Self::Event(i) => json!(i),
            _ => Json::Null,
        }
    }
}
struct Eval<'a> {
    scope: Scope,
    vm: Option<&'a Vm>,
    evidence: &'a Evidence<'a>,
    defs: &'a Definitions,
    globals: Vars,
    fuel: &'a mut usize,
    detail: Json,
    witness: Json,
    used_algebra: bool,
    max_radial_error: Option<f64>,
    depth: usize,
}
impl Eval<'_> {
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
                    if let Some(Definition::Const(x)) = self.defs.get(s) {
                        return self.value(x, &Vars::new());
                    }
                }
                if self.scope == Scope::Instance {
                    let vm = self.vm.unwrap();
                    match s.as_str() {
                        "audio.eventCount" => return Ok(n(vm.audio.events.len())),
                        "preClipPeak" | "mix.preClipPeak" | "mix.clippedFrames" | "mix.frames" => {
                            if vm.options.svg_only {
                                return Err("No mix in SVG-only mode".into());
                            }
                            return Ok(match s.as_str() {
                                "mix.clippedFrames" => n(vm.audio.clipped_frames),
                                "mix.frames" => n(vm.audio.pcm.len() / 8),
                                _ => real(vm.audio.peak),
                            });
                        }
                        _ => {}
                    }
                }
                if self.scope == Scope::Artifact && s.starts_with("wav.") {
                    let wav = self.evidence.wav()?;
                    return match s.as_str() {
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
                let mut a = self.value(&args[0], local)?;
                for (op, b) in ops.iter().zip(&args[1..]) {
                    let b = self.value(b, local)?;
                    if !self.compare(&a, op, &b)? {
                        if self.detail.is_null() {
                            self.detail = json!({"left":a.json(),"operator":op,"right":b.json()})
                        }
                        return Ok(Val::Bool(false));
                    }
                    a = b;
                }
                Ok(Val::Bool(true))
            }
            Term::Apply(op, args) => {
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
                self.apply(op, &values)
            }
        }
    }
    fn compare(&mut self, a: &Val, op: &str, b: &Val) -> Check<bool> {
        self.detail = Json::Null;
        match (a, b) {
            (Val::Center(id, time, target), Val::N(e)) if matches!(op, "≤" | "<=") => {
                let e = e.singleton()?;
                if e < &Q::zero() {
                    return Err("Negative tolerance".into());
                }
                let sample = self.evidence.circles()?.offset(id, time, target)?;
                if sample.0 > e.pow(2) {
                    self.detail = artifact::evidence(&sample);
                    self.detail["object"] = json!(id);
                    self.detail["limit"] = json!(show(e));
                    return Ok(false);
                }
                Ok(true)
            }
            (Val::Radial(id, r), Val::N(e)) if matches!(op, "≤" | "<=") => {
                let s = self.evidence.circles()?;
                self.charge(64 * s.segments(id)?)?;
                let range = s.distances(id, None)?;
                let observed = range.approx_radial_error(r);
                if let Some(x) = observed {
                    self.max_radial_error = Some(self.max_radial_error.map_or(x, |old| old.max(x)));
                }
                if let Some(p) = range.radial(r, e.singleton()?)? {
                    self.detail = artifact::evidence(p);
                    self.detail["object"] = json!(id);
                    self.detail["radius"] = json!(show(r));
                    self.detail["deviation_px_approx"] = json!(observed);
                    self.detail["limit"] = json!(e.describe());
                    return Ok(false);
                }
                Ok(true)
            }
            (Val::Bool(x), Val::Bool(y)) => equality(op, x == y),
            (Val::Text(x), Val::Text(y)) => equality(op, x == y),
            (Val::Vector(x), Val::Vector(y)) => {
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
        match (op, args) {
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
            ("abs" | "norm", [N(a)]) => Ok(N(a.abs())),
            ("norm", [Vector(xs)]) => {
                let mut q = Q::zero();
                for x in xs {
                    q += x.exact()?.pow(2);
                }
                let r = Q::new(q.numer().sqrt(), q.denom().sqrt());
                if r.pow(2) != q {
                    return Err("Irrational norm needs a certified bound".into());
                }
                Ok(num(r))
            }
            ("vector", xs) if xs.len() <= 4 && xs.iter().all(|x| matches!(x, N(_))) => {
                Ok(Vector(xs.to_vec()))
            }
            ("[]", [Vector(xs), i]) => xs
                .get(i.index()?)
                .cloned()
                .ok_or_else(|| "Vector index outside range".into()),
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
                    ".track" => e.track,
                    ".startFrame" => e.start,
                    ".frames" => e.frames,
                    _ => return Err(format!("Unsupported event field {field}")),
                }))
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
                    self.detail = artifact::evidence(p);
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
        let mut vars = local.clone();
        let size = match set {
            Set::Fin(expr) => {
                let n = self.value(expr, local)?.index()?;
                if n == 0 {
                    return Ok(Val::Bool(all));
                }
                Some(n)
            }
            Set::Range(a, l, b, r) => {
                let a = self.value(a, local)?.range()?.clone();
                let b = self.value(b, local)?.range()?.clone();
                if a.hi > b.lo || a.hi == b.lo && !(*l && *r) {
                    return Err("Cannot establish a nonempty interval".into());
                }
                for name in names {
                    vars.insert(
                        name.clone(),
                        Val::N(Range {
                            lo: a.lo.clone(),
                            hi: b.hi.clone(),
                        }),
                    );
                }
                None
            }
        };
        let mut indices = vec![0usize; names.len()];
        loop {
            if size.is_some() {
                for (k, &i) in names.iter().zip(&indices) {
                    vars.insert(k.clone(), n(i));
                }
            }
            let value = self.value(body, &vars)?.truth()?;
            if value != all {
                if all {
                    for name in names {
                        self.witness[name] = vars[name].json();
                    }
                }
                return Ok(Val::Bool(value));
            }
            let Some(len) = size else { break };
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
        if !super::algebra::proves(target, self.defs, bounds, self.fuel) {
            return Err(reason);
        }
        self.used_algebra = true;
        Ok(true)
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
            if !matches!(this.value(term, &empty).and_then(|v| v.truth()), Ok(false)) {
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
                match self.slice(&claim.term) {
                    Ok(true) => (),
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
        scope: Scope::Input,
        vm: None,
        defs: &Definitions::new(),
        globals: bindings(inputs, rate),
        fuel,
        used_algebra: false,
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
        scope: claim.scope,
        vm: Some(vm),
        defs: &state.definitions,
        globals,
        fuel,
        used_algebra: false,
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
    if let Some(error) = eval.max_radial_error {
        r["max_observed_radial_error_px_approx"] = json!(error);
    }
    if eval.used_algebra {
        r["method"] = "rational_enclosure_and_algebra".into();
    }
    match outcome {
        Ok(true) => r["status"] = "proved".into(),
        Ok(false) => {
            r["status"] = "counterexample".into();
            if !eval.detail.is_null() {
                eval.witness["comparison"] = eval.detail;
            }
            if !eval.witness.is_null() {
                r["witness"] = eval.witness
            }
        }
        Err(reason) => {
            r["status"] = "unknown".into();
            r["reason"] = reason.into();
        }
    }
    r
}
