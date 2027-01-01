mod coverage;
use vela_stdlib::audio::observe::{self, Fact};
mod geometry;
mod search;
use super::{
    artifact::{self, CenterRead, CircleRead},
    ideal::{Definition, Definitions, JS_ADD, JS_SUB},
    linear::{Aff, Solver},
    number::*,
    Check, Claim, Scope,
};
use super::{geometry::Region, svg::charge};
use crate::{
    frontend::{Set, Term},
    Execution,
};
use num_traits::{ToPrimitive, Zero};
use serde_json::{json, Value as Json};
use std::{cell::OnceCell, collections::BTreeMap};

pub(super) struct Evidence<'a> {
    pub(super) svg: Option<&'a [u8]>,
    pub(super) svg_hash: Option<String>,
    pub(super) wav_hash: Option<String>,
    wav: Option<&'a [u8]>,
    scene: OnceCell<Check<super::svg::Scene>>,
    isolated: OnceCell<bool>,
    wave: OnceCell<Check<observe::Wav<'a>>>,
}
impl<'a> Evidence<'a> {
    pub(super) fn new(svg: Option<&'a [u8]>, wav: Option<&'a [u8]>) -> Self {
        Self {
            svg,
            wav,
            svg_hash: svg.map(super::proof::hash),
            wav_hash: wav.map(super::proof::hash),
            scene: OnceCell::new(),
            isolated: OnceCell::new(),
            wave: OnceCell::new(),
        }
    }
    pub(super) fn scene(&self) -> Check<&super::svg::Scene> {
        self.scene
            .get_or_init(|| {
                super::svg::Scene::read(self.svg.ok_or("No exported SVG for this artifact claim. To check one pose, evaluate verify with an object and expected fields on the scene program")?)
            })
            .as_ref()
            .map_err(Clone::clone)
    }
    pub(super) fn isolated(&self) -> Option<&super::svg::Scene> {
        self.svg.filter(|s| s.len() <= 4 << 20)?;
        let scene = self.scene().ok()?;
        self.isolated
            .get_or_init(|| scene.baseline_circles().is_ok())
            .then_some(scene)
    }
    fn circles(&self) -> Check<&super::svg::Scene> {
        let scene = self.scene()?;
        scene.scale()?; // Circle distance proofs require a fixed viewport.
        Ok(scene)
    }
    fn wav(&self) -> Check<&observe::Wav<'a>> {
        self.wave
            .get_or_init(|| observe::wav(self.wav.ok_or("No exported WAV")?))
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
    num(crate::time::seconds(v))
}
impl From<Fact> for Val {
    fn from(f: Fact) -> Self {
        match f {
            Fact::Count(v) => n(v),
            Fact::Flag(v) => Self::Bool(v),
            Fact::Peak(v) => real(v),
        }
    }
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
// A product is visited lazily, last binding first. No materialized grid.
struct Axis<'a> {
    name: &'a str,
    first: i64,
    len: usize,
    index: usize,
}
impl<'a> Axis<'a> {
    fn new(name: &'a str, first: i64, len: usize) -> Self {
        Self {
            name,
            first,
            len,
            index: 0,
        }
    }
    fn bind(axes: &[Self], vars: &mut Vars) {
        for axis in axes {
            let value = i128::from(axis.first) + axis.index as i128;
            vars.insert(axis.name.to_owned(), num(int(value)));
        }
    }
    fn advance(axes: &mut [Self]) -> bool {
        for axis in axes.iter_mut().rev() {
            axis.index += 1;
            if axis.index < axis.len {
                return true;
            }
            axis.index = 0;
        }
        false
    }
}

struct Eval<'a, 'data> {
    trace: super::diagnostic::Trace,
    coverage: coverage::Coverage,
    scope: Scope,
    vm: Option<&'a Execution>,
    evidence: &'a Evidence<'data>,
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
    t.terms().any(|node| {
        matches!(node,Term::Apply(op,_) if matches!(op.as_str(),
        "svg.point"|"@start"|"@end"|"@disk"|"@painted"|"@visible"|"@center"|"@speedCenter"))
    })
}
impl<'a, 'data> Eval<'a, 'data> {
    fn new(
        scope: Scope,
        vm: Option<&'a Execution>,
        defs: &'a Definitions,
        globals: Vars,
        evidence: &'a Evidence<'data>,
        fuel: &'a mut usize,
    ) -> Self {
        Self {
            trace: Default::default(),
            coverage: Default::default(),
            scope,
            vm,
            defs,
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
        }
    }
    fn test(&mut self, term: &Term, local: &Vars) -> Check<bool> {
        self.value(term, local)?.truth()
    }
    fn admissible(&mut self) -> Check<bool> {
        let empty = Vars::new();
        for c in &self.vm.unwrap().verification.spec.requires {
            if !self.test(&c.term, &empty)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn anchor(&mut self, args: &[Term], local: &Vars) -> Check<(String, Range, super::svg::Point)> {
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
        let scene = self.evidence.scene()?;
        let skip = scene.shared_frame([&left, &right], self.fuel)?;
        Ok(Some([
            scene.region(&left, a, &time, skip, self.fuel, &mut self.trace)?,
            scene.region(&right, b, &time, skip, self.fuel, &mut self.trace)?,
        ]))
    }
    fn anchor_distance(&mut self, terms: &[Term], local: &Vars) -> Option<Check<Val>> {
        let [Term::Apply(a, x), Term::Apply(b, y)] = terms else {
            return None;
        };
        if !matches!(a.as_str(), "svg.point" | "@start" | "@end" | "@center")
            || !matches!(b.as_str(), "svg.point" | "@start" | "@end" | "@center")
            || a == "@center" && b == "@center"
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
            Ok(Val::N(self.evidence.scene()?.distance(
                (&a, p, op_a),
                (&b, q, op_b),
                &t,
                self.fuel,
                &mut self.trace,
            )?))
        })())
    }
    fn value(&mut self, t: &Term, local: &Vars) -> Check<Val> {
        charge(self.fuel, 1)?;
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
                        "svg.unresolved" if !vm.document.opaque => {
                            return Ok(n(vm.document.pending.len()))
                        }
                        "svg.duplicateIds" if !vm.document.opaque => {
                            return Ok(n(vm.document.duplicates.len()))
                        }
                        _ => {
                            if let Some(value) = vm.audio.fact(s, &vm.options)? {
                                self.observed_peak |= matches!(value, Fact::Peak(_));
                                return Ok(value.into());
                            }
                        }
                    }
                }
                if self.scope == Scope::Artifact && s == "svg.viewport" {
                    return Ok(Val::Set(self.evidence.scene()?.viewport()?));
                }
                if self.scope == Scope::Artifact && s.starts_with("wav.") {
                    return self.evidence.wav()?.field(s).map(num);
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
                        let result = if self.bounded_subset(lhs, cmp, rhs, local)? {
                            Some(true)
                        } else if let Some(expr) = self.disk_relation(lhs, cmp, rhs, local)? {
                            Some(self.test(&expr, local)?)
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
                    let mut a = match previous {
                        Some(value) => value,
                        None => self.value(&pair[0], local)?,
                    };
                    let mut b = self.value(&pair[1], local)?;
                    let close = if self.scope == Scope::Artifact && ops.len() == 1 {
                        self.refine_gap(pair, op, local, &mut a, &mut b)?
                    } else {
                        None
                    };
                    let length = |t: &Term| matches!(t,Term::Apply(k,_) if k=="dist"||k=="norm");
                    // Report the very operands used by the comparison, including
                    // the viewport conversion for mixed user-space and px terms.
                    let to_px =
                        |v: &Range| v.mul(&Range::point(self.evidence.scene()?.scale()?.clone()));
                    let pixels = match (&a, &b) {
                        (Val::N(x), Val::Pixels(y)) if length(&pair[0]) => {
                            Some((to_px(x)?, y.clone()))
                        }
                        (Val::Pixels(x), Val::N(y)) if length(&pair[1]) => {
                            Some((x.clone(), to_px(y)?))
                        }
                        _ => None,
                    };
                    let gap = match (&a, &b, &pixels) {
                        (_, _, Some((x, y))) | (Val::N(x), Val::N(y), _) => Some((x, y)),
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
                        if let Some((x, y)) = gap {
                            self.trace.comparison = Some((x.clone(), op.clone(), y.clone()));
                        }
                    }
                    if !verdict? {
                        if let Some((x, y)) = &pixels {
                            self.detail = json!({"left":x.describe(),"operator":op,"right":y.describe(),"unit":"px"});
                            super::diagnostic::scalar_failure(&mut self.detail, x, y);
                        } else if self.detail.is_null() {
                            self.detail = json!({"left":a.json(),"operator":op,"right":b.json()});
                            if let (Val::N(x), Val::N(y)) = (&a, &b) {
                                super::diagnostic::scalar_failure(&mut self.detail, x, y);
                            }
                        }
                        if let Some(points) = close {
                            self.detail["closest"] = points;
                        }
                        if let Some((x, y)) = gap.filter(|_| length(&pair[0]) || length(&pair[1])) {
                            let margin = match op.as_str() {
                                "≥" | ">=" | ">" => &y.lo - &x.hi,
                                "≤" | "<=" | "<" => &x.lo - &y.hi,
                                _ => int(0),
                            };
                            if margin > int(0) {
                                self.detail["violation_lower"] =
                                    json!(super::diagnostic::decimal(&margin, false));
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
                    if matches!(
                        op.as_str(),
                        "@start" | "@end" | "@leftStart" | "@leftEnd" | "@leftPoint" | "svg.point"
                    ) {
                        let (id, t, p) = self.anchor(args, local)?;
                        let scene = self.evidence.scene()?;
                        let point = match op.as_str() {
                            "svg.point" => scene.point(&id, &t, p, self.fuel, &mut self.trace),
                            "@leftPoint" => {
                                scene.left_point(&id, &t, p, self.fuel, &mut self.trace)
                            }
                            _ => scene.endpoint_at(&id, op, &t, self.fuel, &mut self.trace),
                        }?;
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
                    let decision = self.test(&args[0], local)?;
                    return self.value(&args[if decision { 1 } else { 2 }], local);
                }
                if matches!(op.as_str(), "∧" | "&&" | "∨" | "||" | "→" | "↔") {
                    let a = self.test(&args[0], local)?;
                    let mut b = || self.test(&args[1], local);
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
                    scene.circle(&r.id)?,
                    scene.scale()?,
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
                let sample =
                    self.evidence
                        .circles()?
                        .offset(id, time, target, CenterRead::Position)?;
                self.compare_center(id, sample, op, e)
            }
            (Val::Radial(id, r), Val::N(e) | Val::Pixels(e)) if matches!(op, "≤" | "<=") => {
                let s = self.evidence.circles()?;
                charge(self.fuel, 64 * s.segments(id)?)?;
                let range = s.distances(id, None)?;
                let observed = range
                    .approx_radial_error(r)
                    .zip(s.scale()?.to_f64())
                    .map(|(a, b)| a * b);
                if let Some(x) = observed {
                    self.max_radial_error = Some(self.max_radial_error.map_or(x, |old| old.max(x)));
                }
                if let Some(p) = range.radial(r, &(e.singleton()? / s.scale()?))? {
                    self.detail = artifact::evidence(&p);
                    self.detail["object"] = json!(id);
                    self.detail["radius"] = json!(show(r));
                    self.detail["scale"] = json!(s.scale()?.to_string());
                    let deviation =
                        p.0.to_f64()
                            .zip(r.to_f64())
                            .zip(s.scale()?.to_f64())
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
        if self.scope == Scope::Artifact {
            if let ([Text(id), time], Some(read)) = (args, CenterRead::parse(op)) {
                let scene = self.evidence.scene()?;
                let range = time.range()?;
                if scene.shifted_circle(id) || range.lo != range.hi {
                    self.trace.object(id);
                    let point =
                        scene.circle_observation(id, CircleRead::Center(read), range, self.fuel)?;
                    return Ok(Vector(point.into_iter().map(N).collect()));
                }
                let (point, _) = self.evidence.circles()?.circle(id)?.at(&range.lo, read)?;
                return Ok(Vector(point.into_iter().map(num).collect()));
            }
        }
        match (op, args) {
            ("@empty", []) if self.scope == Scope::Artifact => Ok(Set(Region::empty())),
            ("@visible" | "@leftVisible", [Text(id), time]) if self.scope == Scope::Artifact => {
                self.trace.object(id);
                Ok(Set(self.evidence.scene()?.visible(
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
                Ok(Set(self.evidence.scene()?.region(
                    id,
                    op,
                    time.range()?,
                    0,
                    self.fuel,
                    &mut self.trace,
                )?))
            }
            ("∪" | "∖" | "∩", [Set(a), Set(b)]) => Ok(Set(a.combine(op, b))),
            ("ᶜ", [Set(a)]) => Ok(Set(a.combine(op, a))),
            ("area", [Set(a)]) => Ok(N(a.area(self.fuel)?)),
            ("dist", [a, b]) if self.scope == Scope::Artifact => {
                Ok(N(a.region()?.distance(&b.region()?, self.fuel)?))
            }
            ("@defined", [_]) => Ok(Bool(true)),
            (".ℝ", [N(_) | Linear(_)]) => Ok(Bool(true)),
            ("+", [N(_) | Linear(_)]) => Ok(args[0].clone()),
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
            (".ℕ" | ".ℤ", [N(a)]) => {
                a.singleton()?;
                Ok(Bool(a.integer(op == ".ℕ", false)))
            }
            ("¬" | "!", [a]) => Ok(Bool(!a.truth()?)),
            ("−" | "-", [N(a)]) => Ok(N(a.mul(&Range::point(int(-1)))?)),
            ("sin" | "cos", [N(a)]) if self.scope == Scope::Ideal => {
                charge(self.fuel, 16)?;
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
                    q = q.add(&x.range()?.square()?)?;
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
            ("ms", [N(a)]) => Ok(N(a.div(&Range::point(int(1000)))?)),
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
                if vm.document.opaque {
                    return Err("No structured SVG".into());
                }
                let mut stack = vm
                    .document
                    .nodes
                    .iter()
                    .map(|n| (n, String::new()))
                    .collect::<Vec<_>>();
                let mut count = 0;
                let mut best = 0;
                while let Some((node, scope)) = stack.pop() {
                    charge(self.fuel, 1)?;
                    if node.namespace == crate::svg::SVG {
                        let rank = if op == "svg.has" {
                            node.attrs
                                .get("id")
                                .map_or(0, |id| crate::svg::scoped_match(&scope, id, name))
                        } else {
                            u8::from(node.name == *name)
                        };
                        if rank > best {
                            best = rank;
                            count = 1;
                        } else if rank != 0 && rank == best {
                            count += 1;
                        }
                    }
                    let scope = crate::svg::child_scope(&scope, node);
                    stack.extend(node.children.iter().map(|n| (n, scope.clone())));
                }
                Ok(if op == "svg.has" {
                    Bool(count == 1)
                } else {
                    n(count)
                })
            }
            ("wav.sample", [frame, channel]) if self.scope == Scope::Artifact => {
                let (i, c) = (frame.index()?, channel.index()?);
                self.evidence.wav()?.sample(i, c).map(num)
            }
            ("event", [i]) if self.scope == Scope::Instance => Ok(Event(i.index()?)),
            (field, [Event(i)]) if self.scope == Scope::Instance => {
                let vm = self.vm.unwrap();
                vm.audio.event_field(*i, field, &vm.options).map(Val::from)
            }
            ("@gap", [Pixels(n)]) if n.singleton()? >= &Q::zero() => {
                Ok(num(n.singleton()? / self.evidence.circles()?.scale()?))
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
                if self.evidence.scene()?.shifted_circle(id) {
                    return Ok(N(self.evidence.scene()?.circle_observation(
                        id,
                        CircleRead::Radius,
                        &Range::point(int(0)),
                        self.fuel,
                    )?[0]
                        .clone()));
                }
                Ok(num(self.evidence.circles()?.circle(id)?.r.clone()))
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
                charge(self.fuel, 64 * s.segments(a)?.max(s.segments(b)?))?;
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
                    if let Some(def @ Definition::Function { .. }) = self.defs.get(op) {
                        return def.invoke(
                            args.iter().cloned(),
                            || format!("Wrong arity for {op}"),
                            |term, env| self.value(term, env),
                        );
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
                    self.trace.empty_paint = None;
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
        if all && self.scope == Scope::Artifact && names == ["t"] {
            if let (
                Set::Range(lo, _, hi, _),
                Term::Quantify(true, indices, domain @ Set::Fin(n), inner),
            ) = (set, body)
            {
                if !indices.contains(&names[0])
                    && n.independent(|k| names.contains(k))
                    && lo.independent(|k| indices.contains(k))
                    && hi.independent(|k| indices.contains(k))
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
                let interval = Range {
                    lo: a.lo.clone(),
                    hi: b.hi.clone(),
                };
                for name in names {
                    vars.insert(name.clone(), Val::N(interval.clone()));
                }
                let time = all
                    && self.scope == Scope::Artifact
                    && names.len() == 1
                    && *l
                    && a.lo == a.hi
                    && b.lo == b.hi;
                if time && a.lo.is_zero() && b.lo > Q::zero() {
                    if let Some(result) = self.circle_cycle(&names[0], &b.lo, *r, body, &vars)? {
                        return Ok(Val::Bool(result));
                    }
                }
                if time && uses_point(body) {
                    let record =
                        self.depth == 1 && names == ["t"] && self.coverage.checks.len() < 64;
                    let started = self.trace.intervals;
                    if record {
                        self.coverage.begin(body);
                    }
                    let result = self.time_interval(&names[0], body, &mut vars, interval, *r);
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
        let mut axes: Vec<_> = finite
            .into_iter()
            .flat_map(|(first, len)| names.iter().map(move |k| Axis::new(k, first, len)))
            .collect();
        loop {
            Axis::bind(&axes, &mut vars);
            let verdict = self.test(body, &vars);
            if !matches!(verdict, Ok(value) if value==all) {
                if all && (self.replay || verdict.is_ok()) {
                    for name in names {
                        self.witness[name] = vars[name].json();
                    }
                }
                return verdict.map(Val::Bool);
            }
            if !Axis::advance(&mut axes) {
                break;
            }
        }
        Ok(Val::Bool(all))
    }
    fn slice(&mut self, term: &Term) -> Check<bool> {
        let empty = Vars::new();
        let reason = match self.test(term, &empty) {
            Ok(answer) => return Ok(answer),
            Err(reason) => reason,
        };
        let target = match term {
            Term::Apply(op, parts)
                if op == "→" && matches!(self.test(&parts[0], &empty), Ok(true)) =>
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
            charge(self.fuel, 1)?;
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
        if !self.admissible()? {
            return Ok(true);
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
        self.test(inner, &local)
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
        if !self.admissible()? {
            return Ok(false);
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
        let verdict = self.test(term, env);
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
            charge(this.fuel, spec.params.len() + 1)?;
            this.witness = Json::Null;
            this.detail = Json::Null;
            if !matches!(this.admissible(), Ok(true)) || !this.refutes(term, &empty) {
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
            let Some((lo, _, hi, _)) = p.domain.bounds else {
                self.globals.remove(&p.name);
                continue;
            };
            if p.domain.kind == "ℝ" {
                self.globals.insert(
                    p.name.clone(),
                    Val::N(Range {
                        lo: crate::time::seconds(lo),
                        hi: crate::time::seconds(hi),
                    }),
                );
            } else {
                let (first, len) = p.domain.integers(&p.name)?;
                discrete.push(Axis::new(&p.name, first, len));
            }
        }
        let empty = Vars::new();
        loop {
            charge(self.fuel, 1 + discrete.len())?;
            Axis::bind(&discrete, &mut self.globals);
            // Only a refuted precondition excludes the entire slice.
            if !spec
                .requires
                .iter()
                .any(|c| matches!(self.test(&c.term, &empty), Ok(false)))
            {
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
            if !Axis::advance(&mut discrete) {
                break;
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
    Eval::new(
        Scope::Input,
        None,
        &Definitions::new(),
        bindings(inputs, rate),
        &Evidence::new(None, None),
        fuel,
    )
    .test(&claim.term, &Vars::new())
}
pub(super) fn verify(
    vm: &Execution,
    claim: &Claim,
    evidence: &Evidence<'_>,
    fuel: &mut usize,
) -> Json {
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
    let mut eval = Eval::new(
        claim.scope,
        Some(vm),
        &state.definitions,
        globals,
        evidence,
        fuel,
    );
    let outcome = if claim.scope == Scope::Ideal {
        eval.family(claim)
    } else {
        eval.test(&claim.term, &Vars::new())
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
                eval.witness["mix"] = vm
                    .audio
                    .witness(&vm.options, |file, at| vm.sources[file].position(at));
            }
            if let Some(paint) = eval.trace.empty_paint.take() {
                if let Some(id) = paint["definition"].as_str() {
                    eval.trace.object(id);
                }
                eval.witness["empty_paint"] = paint;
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

fn object_sources(vm: &Execution, ids: &[String]) -> Vec<Json> {
    let mut matches = vec![(0, Vec::new()); ids.len()];
    let mut nodes = vm
        .document
        .nodes
        .iter()
        .map(|n| (n, String::new()))
        .collect::<Vec<_>>();
    while let Some((node, scope)) = nodes.pop() {
        if let Some(id) = node.attrs.get("id") {
            for (target, (best, sources)) in ids.iter().zip(&mut matches) {
                let rank = crate::svg::scoped_match(&scope, id, target);
                if rank == 0 || rank < *best {
                    continue;
                }
                if rank > *best {
                    *best = rank;
                    sources.clear();
                }
                if sources.len() < 4 {
                    let mut source = vm.sources[node.file].position(node.at);
                    source["id"] = json!(id);
                    sources.push(source);
                }
            }
        }
        let scope = crate::svg::child_scope(&scope, node);
        nodes.extend(node.children.iter().map(|n| (n, scope.clone())));
    }
    matches
        .into_iter()
        .flat_map(|(_, sources)| sources)
        .collect()
}
