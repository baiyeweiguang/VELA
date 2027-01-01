use super::*;
use sha2::{Digest, Sha256};
pub(super) fn hash(data: &[u8]) -> String {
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
fn domains(state: &State) -> Vec<(&String, &Domain)> {
    state
        .spec
        .params
        .iter()
        .map(|p| (&p.name, &p.domain))
        .collect()
}
pub(super) fn contract(state: &State) -> String {
    let inputs = domains(state);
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
use crate::{cache, frontend::Term};
use std::collections::BTreeSet;
const ABI: &str = "vela-proof-26";
#[derive(Default)]
struct Use<'a> {
    names: BTreeSet<&'a str>,
    pending: Vec<&'a str>,
    trajectory: bool,
    svg: bool,
    circles: BTreeSet<&'a str>,
    wav: bool,
}
impl<'a> Use<'a> {
    fn term(&mut self, t: &'a Term) {
        for node in t.terms() {
            let name = match node {
                Term::Name(k) => {
                    self.svg |= k == "svg.viewport";
                    k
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
                    match (op.as_str(), args.first()) {
                        (name, Some(Term::String(id)))
                            if matches!(name, "@radius" | "@leftRadius")
                                || artifact::CenterRead::parse(name).is_some() =>
                        {
                            self.circles.insert(id);
                        }
                        ("@all" | "@empty" | "@defined" | "@unknown", _) => {}
                        (
                            "px" | "centerError" | "separated" | "radialError" | "trajectoryError",
                            _,
                        ) => self.svg = true,
                        _ => {
                            self.svg |= op.starts_with("svg.")
                                || op.starts_with('@') && !op.starts_with("@js")
                        }
                    }
                    op
                }
                _ => continue,
            };
            self.wav |= name.starts_with("wav.");
            if self.names.insert(name) {
                self.pending.push(name);
            }
        }
    }
    // A literal centre/radius/velocity depends only on its resolved
    // circle and viewport in the strict, isolated profile. CSS, transforms,
    // references, ambiguous aliases and visibility retain the full digest.
    fn geometry(&self, data: &evaluate::Evidence<'_>) -> Option<String> {
        if self.svg || self.circles.is_empty() {
            return None;
        }
        let scene = data.isolated()?;
        let mut objects = Vec::with_capacity(self.circles.len());
        for id in &self.circles {
            let node = &scene.elements[scene.index(id).ok()?].node;
            let attrs: Vec<_> = node
                .attrs
                .iter()
                .filter(|(k, _)| !matches!(k.as_str(), "fill" | "stroke" | "opacity"))
                .collect();
            let clocks: Vec<_> = node.children.iter().map(|a| &a.attrs).collect();
            objects.push((attrs, clocks));
        }
        Some(digest(&(&scene.elements[0].node.attrs, objects)))
    }
    fn expand(&mut self, state: &'a State) -> Vec<(&'a str, &'a ideal::Definition)> {
        // Each binding enters the worklist once, even with recursive calls.
        let mut defs = Vec::new();
        while let Some(name) = self.pending.pop() {
            let Some(d) = state.definitions.get(name) else {
                continue;
            };
            defs.push((name, d));
            match d {
                ideal::Definition::Const { value, .. } => self.term(value),
                ideal::Definition::Function { locals, body, .. } => {
                    for (_, t) in locals {
                        self.term(t);
                    }
                    self.term(body)
                }
            }
        }
        defs.sort_unstable_by_key(|&(k, _)| k);
        defs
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
fn identity(vm: &Execution, c: &Claim, data: &evaluate::Evidence<'_>) -> (String, Json) {
    let state = &vm.verification;
    let mut u = Use::default();
    u.term(&c.term);
    let mut deps = json!({});
    if c.scope == Scope::Ideal {
        let bounds = domains(state);
        let conditions: Vec<_> = state.spec.requires.iter().map(|c| &c.term).collect();
        for t in &conditions {
            u.term(t)
        }
        let defs = u.expand(state);
        deps["definitions"] = json!(defs.iter().map(|(k, _)| k).collect::<Vec<_>>());
        deps["environment"] = json!(digest(&(bounds, conditions, defs, &state.shadowed)));
    } else {
        if u.trajectory || u.names.contains("trajectoryError") {
            let defs = u.expand(state);
            deps["reference"] = json!(digest(&(defs, &state.shadowed)));
        }
        if let Some(key) = u.geometry(data) {
            deps["circle_geometry"] = key.into();
        } else if u.svg || !u.circles.is_empty() {
            deps["svg"] = json!(data.svg_hash);
        }
        if u.wav {
            deps["wav"] = json!(data.wav_hash);
        }
        let values: Vec<_> = u
            .names
            .iter()
            .map(|&k| {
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
    vm: &mut Execution,
    c: &Claim,
    evidence: &evaluate::Evidence<'_>,
    fuel: &mut usize,
) -> Json {
    let (key, deps) = identity(vm, c, evidence);
    // A supplied baseline is a replay, never a request to trust cached verdicts.
    let reusable =
        c.scope != Scope::Instance && vm.options.baseline.is_none() && cache::enabled(vm);
    let cached = if reusable {
        cache::product_get(vm, "proof", key.as_bytes())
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
            cache::product_put(vm, "proof", key.as_bytes(), serde_json::to_vec(&r).unwrap());
        }
        r
    });
    r["claim"] = json!(c.source);
    r["cached"] = json!(hit);
    r
}

// The baseline describes structural properties. Paint-independent geometry
// is available only for the same isolated profile used for motion proofs.
fn fingerprints(evidence: &evaluate::Evidence<'_>, out: &mut Json) {
    let Some(scene) = evidence.isolated() else {
        return;
    };
    let mut geometry = scene.elements[0].node.clone();
    let mut objects = BTreeMap::new();
    for &i in &scene.elements[0].children {
        let node = &scene.elements[i].node;
        objects.insert(
            &node.attrs["id"],
            hash(crate::serialize(std::slice::from_ref(node)).as_bytes()),
        );
        let mut shape = node.clone();
        for k in ["fill", "stroke", "opacity"] {
            shape.attrs.shift_remove(k);
        }
        geometry.children.push(shape);
    }
    out["objects"] = json!(objects);
    out["geometry"] = json!(hash(crate::serialize(&[geometry]).as_bytes()));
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
impl Execution {
    pub(super) fn record_process(&mut self) {
        let state = &mut self.verification;
        let (execution, schedule) = self.audio.proof_digests(&self.options, hash);
        state.execution = execution;
        state.base = json!({"version":1,"contracts":contract(state),"schedule":schedule});
    }
    pub(super) fn record_delivery(&mut self, evidence: &evaluate::Evidence<'_>) -> Result<()> {
        let mut facts = self.verification.base.clone();
        if let Some(hash) = &evidence.svg_hash {
            facts["svg"] = json!(hash);
            fingerprints(evidence, &mut facts);
        }
        if let Some(hash) = &evidence.wav_hash {
            facts["wav"] = json!(hash);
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn isolated_geometry_proof_tracks_viewport_clock_and_resolved_object() {
        let doc = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 60" width="100" height="60"><circle id="a" cx="4" cy="4" r="3" fill="red"><animate attributeName="cx" values="4;8" dur="2s" fill="freeze"/></circle><circle id="b" cx="50" cy="4" r="3"/></svg>"#;
        let mut reads = Use::default();
        let call = Term::Apply("@center".into(), vec![Term::String("a".into())]);
        reads.term(&call);
        let key = |svg: &str| reads.geometry(&evaluate::Evidence::new(Some(svg.as_bytes()), None));
        let original = key(doc);
        assert!(original.is_some());
        assert_eq!(
            original,
            key(&doc.replace("red", "blue").replace("50", "49"))
        );
        for changed in [
            doc.replace("4;8", "4;6"),
            doc.replace("2s", "1s"),
            doc.replace("60", "80"),
            doc.replace("r=\"3\"", "r=\"2\""),
        ] {
            assert_ne!(original, key(&changed));
        }
        assert!(key(&doc.replace("id=\"b\"", "id=\"a\"")).is_none());
        let call = Term::Apply("@visible".into(), vec![Term::String("a".into())]);
        reads.term(&call);
        assert!(reads
            .geometry(&evaluate::Evidence::new(Some(doc.as_bytes()), None))
            .is_none());
    }

    #[test]
    fn baseline_and_claim_share_the_index_but_keep_strict_profile_boundaries() {
        let svg = |body: &str| {
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 60" width="100" height="60">{body}</svg>"#
            )
        };
        let circle = r#"<circle id="eye" cx="4" cy="4" r="3" fill="red"/>"#;
        for (body, eligible) in [
            (circle.to_owned(), true),
            (format!("{circle}<g/>"), false),
            (circle.replace("fill", "class"), false),
        ] {
            let text = svg(&body);
            let evidence = evaluate::Evidence::new(Some(text.as_bytes()), None);
            let scene = evidence.scene().unwrap();
            let before = scene.circle("eye").unwrap();
            let mut facts = json!({});
            fingerprints(&evidence, &mut facts);
            assert_eq!(facts["geometry"].is_string(), eligible);
            assert_eq!(facts["objects"]["eye"].is_string(), eligible);
            assert!(std::ptr::eq(
                before,
                evidence.scene().unwrap().circle("eye").unwrap()
            ));
        }
    }
}
