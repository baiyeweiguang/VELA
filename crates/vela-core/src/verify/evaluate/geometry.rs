//! Recognize mathematical claims over decoded circle centers. Only lower a
//! quantified expression when the clock and bound variable actually match.
//! Other expressions go through the ordinary verifier, never a frame sampler.
use super::*;

fn call<'a>(t: &'a Term, name: &str) -> Option<&'a [Term]> {
    match t {
        Term::Apply(op, args) if op == name => Some(args),
        _ => None,
    }
}
fn difference(t: &Term) -> Option<(&Term, &Term)> {
    let [a, b] = call(t, "-").or_else(|| call(t, "−"))? else {
        return None;
    };
    Some((a, b))
}
fn center(t: &Term) -> Option<(&Term, &Term)> {
    let [id, time] = call(t, "@center")? else {
        return None;
    };
    Some((id, time))
}
fn bound(t: &Term, name: &str) -> bool {
    matches!(t,Term::Name(n) if n==name)
}
fn coordinates(v: Val) -> Check<artifact::Point> {
    if let Val::Vector(v) = v {
        if let [x, y] = v.as_slice() {
            return Ok([x.exact()?.clone(), y.exact()?.clone()]);
        }
    }
    Err("Expected a fixed two-coordinate vector".into())
}

impl Eval<'_> {
    fn circle_id(&mut self, t: &Term, local: &Vars) -> Check<String> {
        let Val::Text(id) = self.value(t, local)? else {
            return Err("Expected a circle ID".into());
        };
        self.trace.object(&id);
        Ok(id)
    }

    // For a single timestamp compare squared rational distances directly.
    // px(e) scales by the exported viewport, a bare e uses SVG user units.
    pub(super) fn center_bound(
        &mut self,
        lhs: &Term,
        op: &str,
        rhs: &Term,
        local: &Vars,
    ) -> Check<Option<bool>> {
        let Some([v]) = call(lhs, "norm") else {
            return Ok(None);
        };
        let (p, q) = difference(v).map_or((v, None), |(p, q)| (p, Some(q)));
        let left = call(p, "@leftCenter");
        let Some([id, time]) = left.or_else(|| call(p, "@center")) else {
            return Ok(None);
        };
        let id = self.circle_id(id, local)?;
        let time = self.value(time, local)?.exact()?.clone();
        let target = match q {
            Some(t) => coordinates(self.value(t, local)?)?,
            None => [Q::zero(), Q::zero()],
        };
        let mut e = self.value(rhs, local)?.exact()?.clone();
        let scene = self.evidence.circles()?;
        if call(rhs, "px").is_none() {
            e *= &scene.scale;
        }
        let sample = scene.offset(&id, &time, &target, left.is_some())?;
        self.compare_center(&id, sample, op, &e).map(Some)
    }

    pub(super) fn compare_center(
        &mut self,
        id: &str,
        sample: artifact::Sample,
        op: &str,
        e: &Q,
    ) -> Check<bool> {
        let scale = &self.evidence.circles()?.scale;
        let order = if e < &Q::zero() {
            std::cmp::Ordering::Greater
        } else {
            (&sample.0 * scale.pow(2)).cmp(&e.pow(2))
        };
        let ok = match op {
            "≤" | "<=" => !order.is_gt(),
            "≥" | ">=" => !order.is_lt(),
            "<" => order.is_lt(),
            ">" => order.is_gt(),
            "=" | "==" | "===" => order.is_eq(),
            "≠" | "!=" | "!==" => !order.is_eq(),
            _ => return Err("Expected a distance comparison".into()),
        };
        if !ok {
            self.detail = artifact::evidence(&sample);
            self.detail["object"] = json!(id);
            self.detail["scale"] = json!(scale.to_string());
            self.detail["limit"] = json!(show(e));
            self.detail["operator"] = json!(op);
        }
        Ok(ok)
    }

    fn moving_id(
        &mut self,
        id: &Term,
        t: &Term,
        name: &str,
        end: &Q,
        local: &Vars,
    ) -> Check<String> {
        if !bound(t, name) {
            return Err("Use the quantified time directly in center(t)".into());
        }
        let id = self.circle_id(id, local)?;
        if self
            .evidence
            .circles()?
            .get(&id)?
            .duration
            .as_ref()
            .is_some_and(|d| d != end)
        {
            return Err("Expected one complete circle animation period".into());
        }
        Ok(id)
    }

    pub(super) fn circle_cycle(
        &mut self,
        name: &str,
        end: &Q,
        closed: bool,
        body: &Term,
        local: &Vars,
    ) -> Check<Option<bool>> {
        let Term::Chain(ops, terms) = body else {
            return Ok(None);
        };
        if let Some(expr) = disk_relation(ops, terms) {
            return self.circle_cycle(name, end, closed, &expr, local);
        }
        let [lhs, rhs] = terms.as_slice() else {
            return Ok(None);
        };
        let op = ops[0].as_str();
        let (length, radial) = if let Some([error]) = call(lhs, "abs") {
            let Some((length, r)) = difference(error) else {
                return Ok(None);
            };
            (length, Some(r))
        } else {
            (lhs, None)
        };
        let Some([v]) = call(length, "norm") else {
            return Ok(None);
        };
        let (p, q) = difference(v).map_or((v, None), |(p, q)| (p, Some(q)));
        let Some((id, t)) = center(p) else {
            return Ok(None);
        };
        let id = self.moving_id(id, t, name, end, local)?;
        let scene = self.evidence.circles()?;
        let limit = self.value(rhs, local)?.exact()?.clone();
        let pixels = call(rhs, "px").is_some();
        let epsilon = if pixels {
            limit.clone()
        } else {
            &limit * &scene.scale
        };
        let mut other = None;
        let mut origin = [Q::zero(), Q::zero()];
        if let Some(target) = q {
            if let Some((id, t)) = center(target) {
                if bound(t, name) {
                    other = Some(self.moving_id(id, t, name, end, local)?);
                } else {
                    origin = coordinates(self.value(target, local)?)?;
                }
            } else if let Term::Apply(f, args) = target {
                if self.defs.contains_key(f) && args.last().is_some_and(|v| bound(v, name)) {
                    if closed || radial.is_some() || !matches!(op, "≤" | "<=") {
                        return Err(
                            "Compare trajectory error with ≤ on the half-open cycle [0,T)".into(),
                        );
                    }
                    let args = args[..args.len() - 1]
                        .iter()
                        .map(|v| self.value(v, local)?.exact().cloned())
                        .collect::<Check<_>>()?;
                    let reference = super::super::trajectory::Reference {
                        id,
                        function: f.clone(),
                        args,
                    };
                    return self
                        .compare(&Val::Reference(reference), op, &num(epsilon))
                        .map(Some);
                }
                origin = coordinates(self.value(target, local)?)?;
            } else {
                origin = coordinates(self.value(target, local)?)?;
            }
        }
        let radius = radial
            .map(|r| self.value(r, local)?.exact().cloned())
            .transpose()?;
        if let Some(r) = &radius {
            if !matches!(op, "≤" | "<=") {
                return Err("Expected ≤ for a radial error bound".into());
            }
            if q.is_none() {
                return self
                    .compare(&Val::Radial(id, r.clone()), op, &num(epsilon))
                    .map(Some);
            }
        }
        let mut segments = scene.segments(&id)?;
        if let Some(b) = &other {
            segments = segments.max(scene.segments(b)?)
        }
        self.charge(64 * segments)?;
        let range = scene.relative(&id, other.as_deref(), &origin)?;
        let threshold = if pixels { limit / &scene.scale } else { limit };
        let failure = if let Some(r) = radius {
            range.radial(&r, &threshold)?
        } else {
            range.violation(op, &threshold)?
        };
        if let Some(sample) = failure {
            self.detail = artifact::evidence(&sample);
            self.detail["objects"] = json!(std::iter::once(id).chain(other).collect::<Vec<_>>());
            self.witness[name] = json!(show(&sample.1));
            return Ok(Some(false));
        }
        Ok(Some(true))
    }
}

// Closed disks, so touching counts as intersection. Reduce both instantaneous
// and whole-cycle predicates to the same distance comparisons.
pub(super) fn disk_relation(ops: &[String], terms: &[Term]) -> Option<Term> {
    let [a, b] = terms else { return None };
    let apply = |name: &str, args| Term::Apply(name.into(), args);
    let disk = |t: &Term| {
        let left = call(t, "@leftDisk");
        let args = left.or_else(|| call(t, "@disk"))?;
        Some((
            apply(
                if left.is_some() {
                    "@leftCenter"
                } else {
                    "@center"
                },
                args.to_vec(),
            ),
            apply("@radius", vec![args[0].clone()]),
        ))
    };
    let distance = |x, y| apply("norm", vec![apply("-", vec![x, y])]);
    let compare = |x, op: &str, y| Term::Chain(vec![op.into()], vec![x, y]);
    let apart = |pair: &[Term], gap: Option<&Term>| {
        let [x, y] = pair else { return None };
        let (p, r) = disk(x)?;
        let (q, s) = disk(y)?;
        let mut limit = apply("+", vec![r, s]);
        if let Some(g) = gap {
            limit = apply(
                "+",
                vec![
                    limit,
                    apply(
                        if call(g, "px").is_some() {
                            "@pixelGap"
                        } else {
                            "@gap"
                        },
                        vec![g.clone()],
                    ),
                ],
            );
        }
        Some(compare(distance(p, q), ">", limit))
    };
    match ops[0].as_str() {
        "=" | "==" if call(b, "@empty").is_some() => apart(call(a, "∩")?, None),
        ">" => apart(call(a, "dist")?, Some(b)),
        "⊆" => {
            let (p, r) = disk(a)?;
            let (q, s) = disk(b)?;
            Some(compare(distance(p, q), "≤", apply("-", vec![s, r])))
        }
        "∈" => {
            let (q, s) = disk(b)?;
            Some(compare(distance(q, a.clone()), "≤", s))
        }
        _ => None,
    }
}
