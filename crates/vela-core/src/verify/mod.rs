//! Read-only contracts. The normal VM owns no proof values. Only selected
//! scalar bindings cross the boundary, never a live closure or a JS handle.
mod algebra;
mod animation;
mod artifact;
mod component;
mod diagnostic;
mod evaluate;
mod geometry;
mod ideal;
mod linear;
mod number;
mod observation;
mod proof;
mod svg;
mod trajectory;
mod writes;
use crate::{
    frontend::{Claim, Contracts, Domain, Scope},
    ir::{Program, StmtKind},
    Env, Error, Execution, Result, Value,
};
use serde_json::{json, Value as Json};
use std::{
    collections::{BTreeMap, HashMap},
    rc::Rc,
};
type Check<T> = std::result::Result<T, String>;

// Read-only walkers must include dependencies from quantifier bounds.
impl crate::frontend::Term {
    fn terms(&self) -> impl Iterator<Item = &Self> {
        use crate::frontend::Set;
        let mut stack = vec![self];
        std::iter::from_fn(move || {
            let t = stack.pop()?;
            match t {
                Self::Apply(_, args) | Self::Chain(_, args) => stack.extend(args.iter().rev()),
                Self::Guard(_, value) => stack.push(value),
                Self::Quantify(_, _, set, body) => {
                    stack.push(body);
                    match set {
                        Set::Fin(n) => stack.push(n),
                        Set::Range(a, _, b, _) => stack.extend([b.as_ref(), a.as_ref()]),
                        Set::Integers { .. } => (),
                    }
                }
                _ => (),
            }
            Some(t)
        })
    }
    fn independent(&self, captures: impl Fn(&String) -> bool + Copy) -> bool {
        match self {
            Self::Name(n) => !captures(n),
            Self::Number(_) | Self::String(_) => true,
            Self::Apply(_, args) => args.iter().all(|v| v.independent(captures)),
            _ => false,
        }
    }
}

#[derive(Default)]
pub(crate) struct State {
    pub inputs: BTreeMap<String, f64>,
    pub types: HashMap<(usize, usize), Rc<Domain>>,
    pub guarded: bool,
    spec: Contracts,
    values: BTreeMap<String, Json>,
    arrays: BTreeMap<String, Vec<f64>>,
    definitions: ideal::Definitions,
    array_writes: Rc<writes::ArrayWrites>,
    shadowed: Option<String>,
    results: Vec<Json>,
    components: Vec<Json>,
    execution: String,
    base: Json,
    baseline: Json,
    deferred: bool,
}
impl State {
    pub(super) fn active(&self) -> bool {
        !self.spec.claims.is_empty() || !self.components.is_empty() || !self.inputs.is_empty()
    }
    pub(crate) fn needs_ideal(&self) -> bool {
        self.spec
            .claims
            .iter()
            .any(|c| c.scope == Scope::Ideal || proof::references_function(c))
    }
    pub(crate) fn library_compatible(&self) -> bool {
        self.inputs.is_empty() && self.spec.claims.iter().all(|c| c.scope == Scope::Ideal)
    }

    pub fn report(&self) -> Option<Json> {
        if !self.active() {
            return None;
        }
        Some(json!({
            "parameters":self.inputs,
            "baseline":self.baseline,
            "components":self.components,
            "domains":self.spec.params.iter().map(|p| json!({"name":p.name,"domain":p.domain.label(),"default":p.default})).collect::<Vec<_>>(),
            "where":self.spec.requires.iter().map(|c|&c.source).collect::<Vec<_>>(),
            "claims":self.results
        }))
    }
}
impl Domain {
    // Integer products always enumerate safe, representable input values.
    fn integers(&self, key: &str) -> Check<(i64, usize)> {
        let (a, l, b, h) = self.bounds.ok_or("Missing parameter bounds")?;
        let min = if self.kind == "ℕ" {
            0.
        } else {
            -(number::MAX_INTEGER as f64)
        };
        let lo = (a.ceil() + f64::from(!l && a.fract() == 0.)).max(min);
        let hi = b.floor() - f64::from(!h && b.fract() == 0.);
        if hi < lo {
            return Err(format!("Empty integer domain for {key}"));
        }
        if hi - lo > 4096. || hi > number::MAX_INTEGER as f64 {
            return Err(format!(
                "Integer domain for {key} exceeds the enumeration budget"
            ));
        }
        Ok((lo as i64, (hi - lo) as usize + 1))
    }
    fn accepts(&self, x: f64) -> bool {
        x.is_finite()
            && match self.kind.as_str() {
                "ℕ" | "ℤ" => {
                    x.fract() == 0.0
                        && x.abs() <= number::MAX_INTEGER as f64
                        && (self.kind == "ℤ" || x >= 0.)
                }
                _ => true,
            }
            && self
                .bounds
                .is_none_or(|(a, l, b, r)| (x > a || l && x == a) && (x < b || r && x == b))
    }
    pub(crate) fn validate(&self, v: &Value, at: usize, name: &str) -> Result<()> {
        let valid = if self.dim() == 0 {
            v.as_num().is_some_and(|n| self.accepts(n))
        } else if let Value::Array(a) = v {
            let a = a.borrow();
            a.len() == self.dim()
                && a.iter()
                    .all(|n| n.as_num().is_some_and(|n| self.accepts(n)))
        } else {
            false
        };
        if valid {
            return Ok(());
        }
        let repr = self.label();
        let mut err = Error::new(at, "E_DOMAIN", format!("{name} must be in {repr}"));
        err.details.insert("domain".into(), repr.into());
        if let Some(x) = v.scalar() {
            err.details.insert("actual".into(), x);
        }
        Err(err)
    }
    fn label(&self) -> String {
        let mut repr = self.kind.clone();
        if let Some((a, l, b, r)) = self.bounds {
            repr.push_str(&format!(
                "{}{a},{b}{}",
                if l { "[" } else { "(" },
                if r { "]" } else { ")" }
            ));
        }
        repr
    }
    fn obligation(&self, at: usize, name: &str) -> Claim {
        use crate::frontend::Term::{Apply, Chain, Name, Number};
        let value = Name(name.into());
        let mut term = Apply(format!(".{}", self.kind), vec![value.clone()]);
        if let Some((a, l, b, r)) = self.bounds {
            let op = |closed| if closed { "≤".into() } else { "<".into() };
            let bounds = Chain(
                vec![op(l), op(r)],
                vec![Number(a.to_string()), value, Number(b.to_string())],
            );
            term = Apply("∧".into(), vec![term, bounds]);
        }
        Claim {
            at,
            observations: vec![],
            source: format!("{name}: {}", self.label()),
            scope: Scope::Ideal,
            term,
        }
    }
}

/// Immutable inputs needed to repeat delivery checks after a Python exporter
/// trims or pads the audio. Retains no live VM, closures, or audio buffers.
pub struct DeliveryPlan {
    definitions: ideal::Definitions,
    shadowed: Option<String>,
    base: Json,
    baseline: Option<Json>,
    budget: usize,
    source: crate::Source,
    rate: usize,
    strict: bool,
    inputs: BTreeMap<String, f64>,
    values: BTreeMap<String, Json>,
    arrays: BTreeMap<String, Vec<f64>>,
    claims: Vec<Claim>,
}
impl DeliveryPlan {
    pub fn verify(&self, svg: Option<&[u8]>, wav: Option<&[u8]>) -> Result<Vec<String>> {
        let mut vm = Execution::script(crate::Options {
            sample_rate: self.rate,
            strict_verification: self.strict,
            baseline: self.baseline.clone(),
            verification_steps: self.budget,
            ..Default::default()
        });
        vm.sources.push(self.source.clone());
        vm.verification.definitions.clone_from(&self.definitions);
        vm.verification.shadowed.clone_from(&self.shadowed);
        vm.verification.base.clone_from(&self.base);
        vm.verification.inputs.clone_from(&self.inputs);
        vm.verification.values.clone_from(&self.values);
        vm.verification.arrays.clone_from(&self.arrays);
        vm.verification.spec.claims.clone_from(&self.claims);
        vm.verify_delivery(svg, wav)?;
        Ok(vm
            .trace
            .warnings
            .iter()
            .map(|w| format!("{}: {}", w.code, w.message))
            .collect())
    }
}
impl Execution {
    /// Read claim results without constructing a full inspection manifest.
    pub fn verification_claims(&self) -> &[Json] {
        &self.verification.results
    }

    /// Read verification results without expanding source inspection frames.
    pub fn verification_report(&self) -> Option<Json> {
        self.verification.report()
    }

    pub fn delivery_plan(&self) -> Option<DeliveryPlan> {
        let state = &self.verification;
        let claims: Vec<_> = state
            .spec
            .claims
            .iter()
            .filter(|c| c.scope == Scope::Artifact)
            .cloned()
            .collect();
        if claims.is_empty() && self.options.baseline.is_none() {
            return None;
        }
        Some(DeliveryPlan {
            definitions: if claims.iter().any(proof::references_function) {
                state.definitions.clone()
            } else {
                ideal::Definitions::new()
            },
            shadowed: self.verification.shadowed.clone(),
            base: self.verification.base.clone(),
            baseline: self.options.baseline.clone(),
            budget: self.options.verification_steps,
            source: self.sources[0].clone(),
            rate: self.options.sample_rate,
            strict: self.options.check || self.options.strict_verification,
            inputs: self.verification.inputs.clone(),
            values: self.verification.values.clone(),
            arrays: self.verification.arrays.clone(),
            claims,
        })
    }
    pub(crate) fn install_annotations(&mut self, file: usize, p: &Program) {
        if p.contracts.annotations.is_empty() {
            return;
        }
        // Top-level const initializers are checked even when their inputs are
        // cached. Typed calls and writes need the checked execution path.
        let mut annotations = p.contracts.annotations.clone();
        for stmt in &p.block.code {
            if let StmtKind::Declare {
                mutable: false,
                bindings,
            } = &stmt.kind
            {
                for (e, _) in bindings {
                    if let Some(d) = annotations.remove(&e.at) {
                        self.verification.types.insert((file, e.at), Rc::new(d));
                    }
                }
            }
        }
        if !annotations.is_empty() || file != 0 {
            self.verification.guarded = true;
        }
        for (at, d) in annotations {
            self.verification.types.insert((file, at), Rc::new(d));
        }
    }
    pub(crate) fn prepare_contracts(&mut self, p: &Program) -> Result<()> {
        self.install_annotations(0, p);
        let spec = p.contracts.clone();
        let mut inputs = BTreeMap::new();
        for param in &spec.params {
            param
                .domain
                .validate(&Value::Num(param.default), param.at, &param.name)?;
            inputs.insert(param.name.clone(), param.default);
        }
        // The defaults form an explicit witness that the domain is inhabited.
        let mut fuel = self.options.verification_steps;
        let validate = |inputs: &BTreeMap<String, f64>, fuel: &mut usize| -> Result<()> {
            for claim in &spec.requires {
                let before = *fuel;
                let ok = evaluate::require(claim, inputs, self.options.sample_rate, fuel).map_err(
                    |s| {
                        if s != "Verification budget exceeded" {
                            return Error::new(
                                claim.at,
                                "E_PARAM",
                                format!("Cannot evaluate {}: {s}", claim.source),
                            );
                        }
                        let mut info = diagnostic::Trace::default().unknown(&s);
                        diagnostic::usage(
                            &mut info,
                            self.options.verification_steps,
                            *fuel,
                            before - *fuel,
                        );
                        let mut err = Error::new(
                            claim.at,
                            "E_VERIFY_UNKNOWN",
                            format!(
                                "Cannot evaluate {}: {s}{}",
                                claim.source,
                                diagnostic::summary(&info)
                            ),
                        );
                        err.details.insert(
                            "verification".into(),
                            json!({"scope":"input","claim":claim.source,
                            "status":"unknown","reason":s,"diagnostic":info}),
                        );
                        err
                    },
                )?;
                if !ok {
                    let mut err = Error::new(
                        claim.at,
                        "E_PARAM",
                        format!("Input condition failed: {}", claim.source),
                    );
                    err.details.insert("parameters".into(), json!(inputs));
                    return Err(err);
                }
            }
            Ok(())
        };
        validate(&inputs, &mut fuel)?;
        if !self.options.params.is_empty() {
            for (name, value) in &self.options.params {
                let target = inputs.get_mut(name).ok_or_else(|| {
                    Error::new(0, "E_PARAM", format!("Unknown file input {name}"))
                })?;
                *target = *value;
            }
            for param in &spec.params {
                param
                    .domain
                    .validate(&Value::Num(inputs[&param.name]), param.at, &param.name)?;
            }
            validate(&inputs, &mut fuel)?;
        }
        self.verification.inputs = inputs;
        self.verification.spec = spec;
        Ok(())
    }
    pub(crate) fn capture_contracts(&mut self, p: &Program, env: &Env) {
        let state = &mut self.verification;
        if state.spec.claims.is_empty() {
            return;
        }
        if state.needs_ideal() {
            state.shadowed = ideal::shadowed(p);
            state
                .definitions
                .extend(ideal::definitions(p, &self.sources[0].text, 0, state));
            if state.spec.claims.iter().any(|c| c.scope == Scope::Ideal) {
                state.obligations(p, 0);
            }
        }
        for s in &p.block.code {
            for name in s.binding_names() {
                if let Some((_, v, _)) = env.lookup(name) {
                    if let Some(x) = v.scalar() {
                        state.values.insert(name.into(), x);
                    } else if let Value::Array(a) = v {
                        let a = a.borrow();
                        state
                            .values
                            .insert(format!("{name}.length"), json!(a.len()));
                        if a.len() <= 65536
                            && state.arrays.values().map(Vec::len).sum::<usize>() + a.len() <= 65536
                        {
                            if let Some(numbers) = a
                                .iter()
                                .map(|v| v.as_num().filter(|x| x.is_finite()))
                                .collect::<Option<Vec<_>>>()
                            {
                                state.arrays.insert(name.into(), numbers);
                            }
                        }
                    }
                }
            }
        }
    }

    pub(crate) fn defer_delivery_checks(&mut self) {
        self.verification.deferred = true;
    }
    pub(crate) fn verify_process(&mut self) -> Result<()> {
        if !self.needs_delivery() {
            return Ok(());
        }
        self.record_process();
        self.verify_pass(None, None, false)
    }

    pub(crate) fn verify_build(&mut self, svg: Option<&[u8]>) -> Result<()> {
        if !self.needs_delivery() {
            return Ok(());
        }
        self.verify_process()?;
        if !self.verification.deferred {
            let wav = if self.audio.pcm.is_empty() {
                None
            } else {
                Some((self.provider(0)?.wav)(
                    &self.audio.pcm,
                    self.options.sample_rate,
                )?)
            };
            self.verify_delivery(svg, wav.as_deref())?;
        }
        Ok(())
    }
    pub fn has_artifact_claims(&self) -> bool {
        self.verification
            .spec
            .claims
            .iter()
            .any(|c| c.scope == Scope::Artifact)
    }
    pub fn verify_delivery(&mut self, svg: Option<&[u8]>, wav: Option<&[u8]>) -> Result<()> {
        self.verify_pass(svg, wav, true)
    }
    fn verify_pass(
        &mut self,
        svg: Option<&[u8]>,
        wav: Option<&[u8]>,
        artifact: bool,
    ) -> Result<()> {
        let strict = self.options.check
            || self.options.strict_verification
            || self.options.baseline.is_some();
        let evidence = evaluate::Evidence::new(svg, wav);
        let mut fuel = self.options.verification_steps;
        for i in 0..self.verification.spec.claims.len() {
            let claim = self.verification.spec.claims[i].clone();
            if (claim.scope == Scope::Artifact) != artifact {
                continue;
            }
            let mut report = proof::check(self, &claim, &evidence, &mut fuel);
            report["source"] = self.sources[self.file].position(claim.at);
            if self.file != 0 {
                report["component"] = json!(self.sources[self.file].name)
            }
            let status = report["status"].as_str().unwrap();
            let warning = status == "unknown" && !strict;
            if status != "proved" {
                let code = match (status, warning) {
                    ("unknown", true) => "W_VERIFY_UNKNOWN",
                    ("unknown", false) => "E_VERIFY_UNKNOWN",
                    _ => "E_VERIFY",
                };
                let mut message = format!("{status}: {}", claim.source);
                if let Some(note) = report["reason"].as_str() {
                    message.push_str(&format!(" ({note})"))
                }
                if let Some(d) = report.get("diagnostic") {
                    message.push_str(&diagnostic::summary(d));
                }
                if let Some(w) = report.get("witness") {
                    let mut human = w.clone();
                    if let Some(c) = human.get_mut("comparison").and_then(Json::as_object_mut) {
                        c.remove("squared_distance");
                        c.remove("time");
                        if c.contains_key("display") {
                            // Exact rationals can be hundreds of digits. Keep those in
                            // the structured report, and the pair in the human message.
                            c.remove("values");
                            c.remove("error");
                            if c.contains_key("left") && c.contains_key("right") {
                                c.remove("left");
                                c.remove("right");
                                c.remove("difference");
                            }
                        }
                    }
                    message.push_str(&format!("\n  witness {human}"))
                }
                let at = report["condition"]["source"]["offset"]
                    .as_u64()
                    .map_or(claim.at, |v| v as usize);
                let mut err = Error::new(at, code, message);
                err.file = Some(self.file);
                err.details.insert("verification".into(), report.clone());
                if !warning {
                    self.verification.results.push(report);
                    return Err(err);
                }
                self.trace.warnings.push(err);
            }
            self.verification.results.push(report);
        }
        if artifact {
            self.record_delivery(&evidence)?;
        }
        Ok(())
    }
}
