//! Read-only contracts. The normal VM owns no proof values. Only selected
//! scalar bindings cross the boundary, never a live closure or a JS handle.
mod algebra;
mod artifact;
mod evaluate;
mod ideal;
mod number;
use crate::{
    syntax::{Claim, Contracts, Domain, Program, Scope, StmtKind},
    Env, Error, Result, Value, Vm,
};
use serde_json::{json, Value as Json};
use std::{
    collections::{BTreeMap, HashMap},
    rc::Rc,
};
type Check<T> = std::result::Result<T, String>;

#[derive(Default)]
pub(crate) struct State {
    pub inputs: BTreeMap<String, f64>,
    pub types: HashMap<(usize, usize), Rc<Domain>>,
    pub guarded: bool,
    spec: Contracts,
    values: BTreeMap<String, Json>,
    definitions: ideal::Definitions,
    shadowed: Option<String>,
    results: Vec<Json>,
    deferred: bool,
}
impl State {
    pub fn report(&self) -> Option<Json> {
        if self.spec.claims.is_empty() && self.inputs.is_empty() {
            return None;
        }
        Some(json!({
            "parameters":self.inputs,
            "domains":self.spec.params.iter().map(|p| json!({"name":p.name,"domain":p.domain.label(),"default":p.default})).collect::<Vec<_>>(),
            "where":self.spec.requires.iter().map(|c|&c.source).collect::<Vec<_>>(),
            "claims":self.results
        }))
    }
}
impl Domain {
    fn accepts(&self, x: f64) -> bool {
        x.is_finite()
            && match self.kind.as_str() {
                "ℕ" | "ℤ" => {
                    x.fract() == 0.0
                        && x.abs() <= 9007199254740991.0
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
        use crate::syntax::Term::{Apply, Chain, Name, Number};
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
            source: format!("{name}: {}", self.label()),
            scope: Scope::Ideal,
            term,
        }
    }
}

/// Immutable inputs needed to repeat delivery checks after a Python exporter
/// trims or pads the audio. Retains no live VM, closures, or audio buffers.
pub struct DeliveryPlan {
    source: crate::Source,
    rate: usize,
    strict: bool,
    inputs: BTreeMap<String, f64>,
    values: BTreeMap<String, Json>,
    claims: Vec<Claim>,
}
impl DeliveryPlan {
    pub fn verify(&self, svg: Option<&[u8]>, wav: Option<&[u8]>) -> Result<Vec<String>> {
        let mut vm = Vm::new(crate::Options {
            sample_rate: self.rate,
            strict_verification: self.strict,
            ..Default::default()
        });
        vm.sources.push(self.source.clone());
        vm.verification.inputs.clone_from(&self.inputs);
        vm.verification.values.clone_from(&self.values);
        vm.verification.spec.claims.clone_from(&self.claims);
        vm.verify_delivery(svg, wav)?;
        Ok(vm
            .warnings
            .iter()
            .map(|w| format!("{}: {}", w.code, w.message))
            .collect())
    }
}
impl Vm {
    pub fn delivery_plan(&self) -> Option<DeliveryPlan> {
        self.has_artifact_claims().then(|| DeliveryPlan {
            source: self.sources[0].clone(),
            rate: self.options.sample_rate,
            strict: self.options.check || self.options.strict_verification,
            inputs: self.verification.inputs.clone(),
            values: self.verification.values.clone(),
            claims: self
                .verification
                .spec
                .claims
                .iter()
                .filter(|c| c.scope == Scope::Artifact)
                .cloned()
                .collect(),
        })
    }
    pub(crate) fn install_annotations(&mut self, file: usize, p: &mut Program) {
        if p.contracts.annotations.is_empty() {
            return;
        }
        // Top-level const initializers are checked even when their inputs are
        // cached. Typed calls and writes need the checked execution path.
        let mut annotations = std::mem::take(&mut p.contracts.annotations);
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
    pub(crate) fn prepare_contracts(&mut self, p: &mut Program) -> Result<()> {
        self.install_annotations(0, p);
        let spec = std::mem::take(&mut p.contracts);
        let mut inputs = BTreeMap::new();
        for param in &spec.params {
            param
                .domain
                .validate(&Value::Num(param.default), param.at, &param.name)?;
            inputs.insert(param.name.clone(), param.default);
        }
        // The defaults form an explicit witness that the domain is inhabited.
        let mut fuel = evaluate::BUDGET;
        let validate = |inputs: &BTreeMap<String, f64>, fuel: &mut usize| -> Result<()> {
            for claim in &spec.requires {
                let ok = evaluate::require(claim, inputs, self.options.sample_rate, fuel).map_err(
                    |s| {
                        Error::new(
                            claim.at,
                            "E_PARAM",
                            format!("Cannot evaluate {}: {s}", claim.source),
                        )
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
        if state.spec.claims.iter().any(|c| c.scope == Scope::Ideal) {
            state.shadowed = ideal::shadowed(p);
            state.definitions = ideal::definitions(p, &self.sources[0].text, &state.spec);
            // An annotated constant contributes a proof obligation, never an
            // axiom. Keep the expression in the same graph as explicit claims.
            for s in &p.block.code {
                if let StmtKind::Declare {
                    mutable: false,
                    bindings,
                } = &s.kind
                {
                    for (target, _) in bindings {
                        if let (crate::syntax::ExprKind::Id(name), Some(domain)) =
                            (&target.kind, state.types.get(&(0, target.at)))
                        {
                            if domain.dim() == 0 {
                                state.spec.claims.push(domain.obligation(target.at, name));
                            }
                        }
                    }
                }
            }
        }
        for s in &p.block.code {
            for name in s.binding_names() {
                if let Some((_, v, _)) = env.lookup(name) {
                    if let Some(x) = v.scalar() {
                        state.values.insert(name.into(), x);
                    }
                }
            }
        }
    }

    /// Defer delivery checks until the caller has staged the final encoded
    /// assets (in particular, after export trimming and silence padding).
    pub fn compile_for_export(&mut self, source: &str) -> Result<Vec<u8>> {
        self.verification.deferred = true;
        self.compile(source)
    }
    pub(crate) fn verify_build(&mut self, svg: &[u8]) -> Result<()> {
        if self.verification.spec.claims.is_empty() {
            return Ok(());
        }
        self.verify_pass(None, None, false)?;
        if !self.verification.deferred && self.has_artifact_claims() {
            let wav = if self.audio.pcm.is_empty() {
                None
            } else {
                Some(crate::media::wav(
                    &self.audio.pcm,
                    self.options.sample_rate,
                )?)
            };
            self.verify_delivery(Some(svg), wav.as_deref())?;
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
        let strict = self.options.check || self.options.strict_verification;
        let evidence = evaluate::Evidence::new(svg, wav);
        let mut fuel = evaluate::BUDGET;
        for claim in &self.verification.spec.claims {
            if (claim.scope == Scope::Artifact) != artifact {
                continue;
            }
            let mut report = evaluate::verify(self, claim, &evidence, &mut fuel);
            report["source"] = self.sources[0].position(claim.at);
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
                if let Some(w) = report.get("witness") {
                    let mut human = w.clone();
                    if let Some(c) = human.get_mut("comparison").and_then(Json::as_object_mut) {
                        c.remove("squared_distance");
                        c.remove("time");
                    }
                    message.push_str(&format!("\n  witness {human}"))
                }
                let mut err = Error::new(claim.at, code, message);
                err.details.insert("verification".into(), report.clone());
                if !warning {
                    self.verification.results.push(report);
                    return Err(err);
                }
                self.warnings.push(err);
            }
            self.verification.results.push(report);
        }
        Ok(())
    }
}
