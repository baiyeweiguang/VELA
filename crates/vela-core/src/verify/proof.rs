use super::*;
use sha2::{Digest, Sha256};
fn hash(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}
fn digest(v: &impl serde::Serialize) -> String {
    hash(&serde_json::to_vec(v).expect("serializable proof facts"))
}
fn signature(t: &Term) -> bool {
    match t {
        Term::Quantify(_, _, _, body) => signature(body),
        Term::Apply(op, _) => matches!(op.as_str(), "@defined" | "@unknown"),
        _ => false,
    }
}
pub(super) fn contract(state: &State) -> String {
    let inputs: Vec<_> = state
        .spec
        .params
        .iter()
        .map(|p| (&p.name, &p.domain))
        .collect();
    let clauses: Vec<_> = state
        .spec
        .requires
        .iter()
        .chain(&state.spec.claims)
        .map(|c| (c.scope, &c.term, signature(&c.term).then_some(&c.source)))
        .collect();
    digest(&(inputs, clauses, &state.components))
}

// Proof cache entries refer to canonical terms and their transitive pure
// definitions. Source positions are intentionally attached *after* lookup.
use crate::{
    incremental,
    syntax::{Set, Term},
};
use std::collections::BTreeSet;
const ABI: &str = "vela-proof-19";
#[derive(Default)]
struct Use {
    names: BTreeSet<String>,
    defs: BTreeSet<String>,
    trajectory: bool,
    svg: bool,
    wav: bool,
}
impl Use {
    fn term(&mut self, t: &Term) {
        match t {
            Term::Name(k) => {
                self.svg |= k == "svg.viewport";
                self.wav |= k.starts_with("wav.");
                self.names.insert(k.clone());
            }
            Term::Apply(op, args) => {
                if matches!(op.as_str(), "-" | "−") {
                    if let [Term::Apply(a, _), Term::Apply(b, _)] = args.as_slice() {
                        let trajectory = |p: &str, f: &str| {
                            p == "@center" && !f.starts_with('@') && f != "vector"
                        };
                        self.trajectory |= trajectory(a, b) || trajectory(b, a);
                    }
                }
                self.svg |= matches!(
                    op.as_str(),
                    "@disk"
                        | "@leftDisk"
                        | "@velocity"
                        | "@leftVelocity"
                        | "@speedCenter"
                        | "@leftSpeedCenter"
                        | "@center"
                        | "@leftCenter"
                        | "@radius"
                        | "@leftRadius"
                        | "@leftPoint"
                        | "svg.point"
                        | "px"
                        | "@start"
                        | "@end"
                        | "@leftStart"
                        | "@leftEnd"
                        | "@painted"
                        | "@leftPainted"
                        | "@visible"
                        | "@leftVisible"
                        | "@frame"
                        | "@leftFrame"
                        | "centerError"
                        | "separated"
                        | "radialError"
                        | "trajectoryError"
                );
                self.wav |= op.starts_with("wav.");
                self.names.insert(op.clone());
                for t in args {
                    self.term(t)
                }
            }
            Term::Chain(_, args) => {
                for t in args {
                    self.term(t)
                }
            }
            Term::Guard(_, t) => self.term(t),
            Term::Quantify(_, _, set, t) => {
                match set {
                    Set::Integers { .. } => (),
                    Set::Fin(n) => self.term(n),
                    Set::Range(a, _, b, _) => {
                        self.term(a);
                        self.term(b)
                    }
                }
                self.term(t)
            }
            _ => (),
        }
    }
    fn expand(&mut self, state: &State) {
        // Iterate to a fixed point, including recursive definitions once.
        let mut todo = self.names.clone();
        while let Some(name) = todo.pop_first() {
            if self.defs.contains(&name) {
                continue;
            }
            let Some(d) = state.definitions.get(&name) else {
                continue;
            };
            self.defs.insert(name);
            let mut called = Self::default();
            match d {
                ideal::Definition::Const { value, .. } => called.term(value),
                ideal::Definition::Function { locals, body, .. } => {
                    for (_, t) in locals {
                        called.term(t)
                    }
                    called.term(body)
                }
            }
            for key in called.names {
                if self.names.insert(key.clone()) {
                    todo.insert(key);
                }
            }
        }
    }
}
pub fn references_function(c: &Claim) -> bool {
    if c.scope != Scope::Artifact {
        return false;
    }
    let mut u = Use::default();
    u.term(&c.term);
    u.names.contains("trajectoryError") || u.trajectory
}
pub fn depends_on_svg(c: &Claim) -> bool {
    let mut u = Use::default();
    u.term(&c.term);
    u.svg
}
pub struct Media {
    svg: Option<String>,
    wav: Option<String>,
}
impl Media {
    pub fn new(svg: Option<&[u8]>, wav: Option<&[u8]>) -> Self {
        Self {
            svg: svg.map(hash),
            wav: wav.map(hash),
        }
    }
}

fn identity(vm: &Vm, c: &Claim, data: &Media) -> (String, Json) {
    let state = &vm.verification;
    let mut u = Use::default();
    u.term(&c.term);
    let mut deps = json!({});
    if c.scope == Scope::Ideal {
        let bounds: Vec<_> = state
            .spec
            .params
            .iter()
            .map(|p| (&p.name, &p.domain))
            .collect();
        let conditions: Vec<_> = state.spec.requires.iter().map(|c| &c.term).collect();
        for t in &conditions {
            u.term(t)
        }
        u.expand(state);
        let defs: Vec<_> = u.defs.iter().map(|k| (k, &state.definitions[k])).collect();
        deps["environment"] = json!(digest(&(bounds, conditions, defs, &state.shadowed)));
        deps["definitions"] = json!(u.defs);
    } else {
        if references_function(c) {
            u.expand(state);
            let defs: Vec<_> = u.defs.iter().map(|k| (k, &state.definitions[k])).collect();
            deps["reference"] = json!(digest(&(defs, &state.shadowed)));
        }
        if u.svg {
            deps["svg"] = json!(data.svg);
        }
        if u.wav {
            deps["wav"] = json!(data.wav);
        }
        let values: Vec<_> = u
            .names
            .iter()
            .map(|k| {
                (
                    k,
                    state.inputs.get(k),
                    state.values.get(k),
                    state.arrays.get(k),
                )
            })
            .collect();
        deps["bindings"] = json!(digest(&values));
        if c.scope == Scope::Instance {
            deps["execution"] = json!(state.execution);
        }
    }
    if u.names.contains("sampleRate") {
        deps["rate"] = json!(vm.options.sample_rate)
    }
    (digest(&(ABI, c.scope, &c.term, &deps)), deps)
}
pub fn check(
    vm: &mut Vm,
    c: &Claim,
    data: &Media,
    evidence: &evaluate::Evidence<'_>,
    fuel: &mut usize,
) -> Json {
    let (key, deps) = identity(vm, c, data);
    if let Some(mut accepted) = vm.verification.candidate_proofs.remove(&key) {
        accepted["claim"] = json!(c.source);
        return accepted;
    }
    // A supplied baseline is a replay, never a request to trust cached verdicts.
    let reusable =
        c.scope != Scope::Instance && vm.options.baseline.is_none() && incremental::enabled(vm);
    let cached = if reusable {
        incremental::product_get(vm, "proof", key.as_bytes())
            .and_then(|buf| serde_json::from_slice::<Json>(&buf).ok())
            .filter(|r| {
                r["proof_key"] == key
                    && r["status"] == "proved"
                    && r["evidence"]["dependencies"] == deps
            })
    } else {
        None
    };
    let hit = cached.is_some();
    let mut r = cached.unwrap_or_else(|| {
        let before = *fuel;
        let mut r = evaluate::verify(vm, c, evidence, fuel);
        if let Some(info) = r.get_mut("diagnostic") {
            diagnostic::usage(info, vm.options.verification_steps, *fuel, before - *fuel);
        }
        let coverage = match c.scope {
            Scope::Ideal => "parameter_family",
            Scope::Artifact => "encoded_instance",
            Scope::Instance | Scope::Input => "build_instance",
        };
        r["proof_key"] = json!(key);
        r["evidence"] = json!({
            "verifier": ABI, "dependencies": deps, "coverage": coverage,
            "arithmetic": "rational", "steps": before - *fuel,
        });
        if reusable && r["status"] == "proved" {
            incremental::product_put(vm, "proof", key.as_bytes(), serde_json::to_vec(&r).unwrap());
        }
        r
    });
    r["claim"] = json!(c.source);
    r["cached"] = json!(hit);
    r
}

// The baseline describes structural properties. Paint-independent geometry
// is available only for the same isolated profile used for motion proofs.
fn fingerprints(svg: &[u8], out: &mut Json) {
    out["svg"] = json!(hash(svg));
    if artifact::Scene::read(svg).is_err() {
        return;
    }
    let Ok(mut roots) = crate::media::read_xml(svg) else {
        return;
    };
    let mut objects = BTreeMap::new();
    for n in &mut roots[0].children {
        let id = n.attrs["id"].clone();
        objects.insert(
            id,
            hash(crate::serialize(std::slice::from_ref(n)).as_bytes()),
        );
        for k in ["fill", "stroke", "opacity"] {
            n.attrs.shift_remove(k);
        }
    }
    out["objects"] = json!(objects);
    out["geometry"] = json!(hash(crate::serialize(&roots).as_bytes()));
}
fn mismatch(field: &str) -> Error {
    let mut err = Error::new(
        0,
        "E_BASELINE",
        format!("Protected verification field changed or unavailable: {field}"),
    );
    err.details.insert("field".into(), field.into());
    err
}
fn compare(input: &Json, got: &Json) -> Result<()> {
    let wanted = input
        .pointer("/verification/baseline")
        .or_else(|| input.get("baseline"))
        .unwrap_or(input);
    let fields = wanted.as_object().ok_or_else(|| mismatch("baseline"))?;
    if wanted["version"] != 1 || wanted["contracts"].as_str().is_none() {
        return Err(mismatch("version/contracts"));
    }
    for (k, v) in fields {
        if k == "objects" {
            let ids = v.as_object().ok_or_else(|| mismatch("objects"))?;
            for (id, tag) in ids {
                if !tag.is_string() || got[k][id] != *tag {
                    return Err(mismatch(&format!("objects.{id}")));
                }
            }
        } else if got.get(k) != Some(v) {
            return Err(mismatch(k));
        }
    }
    Ok(())
}
impl Vm {
    pub(super) fn record_process(&mut self) {
        let state = &mut self.verification;
        let schedule: Vec<_> = self
            .audio
            .events
            .iter()
            .map(|e| (e.track, e.start, e.frames))
            .collect();
        state.execution = digest(&(
            self.options.sample_rate,
            &self.options.tracks,
            &schedule,
            self.audio.peak.to_bits(),
            self.audio.peak_position,
            self.audio.clipped_frames,
            self.audio.pcm.len(),
            self.options.svg_only,
        ));
        state.base = json!({"version":1,"contracts":contract(state),
            "schedule":digest(&(self.options.sample_rate,&self.options.tracks,schedule))});
    }
    pub(super) fn record_delivery(&mut self, svg: Option<&[u8]>, wav: Option<&[u8]>) -> Result<()> {
        let mut facts = self.verification.base.clone();
        if let Some(bytes) = svg {
            fingerprints(bytes, &mut facts)
        }
        if let Some(bytes) = wav {
            facts["wav"] = json!(hash(bytes))
        }
        if let Some(expected) = &self.options.baseline {
            compare(expected, &facts)?
        }
        self.verification.baseline = facts;
        Ok(())
    }
    pub fn needs_delivery(&self) -> bool {
        self.options.baseline.is_some() || self.verification.active()
    }
}
