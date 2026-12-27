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
fn frame(t: &Term) -> Option<(&Term, bool)> {
    let left = call(t, "@leftFrame");
    let [time] = left.or_else(|| call(t, "@frame"))? else {
        return None;
    };
    Some((time, left.is_some()))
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
// Orient a geometry comparison independently for each link in a chain.
pub(super) fn ordered<'a>(a: &'a Term, op: &'a str, b: &'a Term) -> (&'a Term, &'a str, &'a Term) {
    let measure = |t: &Term| matches!(t, Term::Apply(name, _) if matches!(name.as_str(), "norm" | "dist" | "abs"));
    if !measure(a) && measure(b) {
        let reverse = match op {
            "<" => ">",
            ">" => "<",
            "≤" | "<=" => "≥",
            "≥" | ">=" => "≤",
            "=" | "==" | "===" | "≠" | "!=" | "!==" => op,
            _ => return (a, op, b),
        };
        return (b, reverse, a);
    }
    (a, op, b)
}

// ‖p-q‖ = ‖q-p‖. Prefer the center observed at the quantified time.
fn norm_terms<'a>(v: &'a Term, clock: Option<&str>) -> (&'a Term, Option<&'a Term>) {
    let Some((a, b)) = difference(v) else {
        return (v, None);
    };
    let preferred = |t: &Term| match clock {
        Some(name) => center(t).is_some_and(|(_, time)| bound(time, name)),
        None => {
            matches!(t, Term::Apply(op, _) if matches!(op.as_str(), "@center" | "@leftCenter" | "@speedCenter" | "@leftSpeedCenter"))
        }
    };
    if !preferred(a) && preferred(b) {
        (b, Some(a))
    } else {
        (a, Some(b))
    }
}

impl Val {
    fn length(&self) -> Check<(Q, bool)> {
        match self {
            Val::Pixels(v) => Ok((v.singleton()?.clone(), true)),
            _ => Ok((self.exact()?.clone(), false)),
        }
    }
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
    // Revisit only ambiguous distances and failures. In particular keep
    // inexpensive separating-axis proofs on their original fast path.
    pub(super) fn refine_gap(
        &mut self,
        pair: &[Term],
        op: &str,
        vars: &Vars,
        a: &mut Val,
        b: &mut Val,
    ) -> Check<Option<Json>> {
        let (measure, cmp, _) = ordered(&pair[0], op, &pair[1]);
        let Some([left, right]) = call(measure, "dist") else {
            return Ok(None);
        };
        if ![left, right]
            .iter()
            .all(|v| matches!(v,Term::Apply(k,_) if matches!(k.as_str(),"@disk"|"@painted")))
        {
            return Ok(None);
        }
        let (value, limit) = if std::ptr::eq(measure, &pair[0]) {
            (a, b)
        } else {
            (b, a)
        };
        let Val::N(value) = value else {
            return Ok(None);
        };
        let threshold = match limit {
            Val::N(n) => n.clone(),
            Val::Pixels(n) => n.op("/", &Range::point(self.evidence.points()?.scale()?))?,
            _ => return Ok(None),
        };
        let coarse = value.compare(cmp, &threshold);
        if coarse == Ok(true)
            || coarse.is_err()
                && self
                    .trace
                    .span
                    .as_ref()
                    .is_some_and(|(_, depth)| *depth < 6)
        {
            return Ok(None);
        }
        // Decode in root coordinates even when the first pass cancelled
        // a common reference frame. Diagnostics use SVG user coordinates.
        let (Val::Set(x), Val::Set(y)) = (self.value(left, vars)?, self.value(right, vars)?) else {
            return Ok(None);
        };
        let Some((bounds, mut info)) = x.proximity(&y, self.fuel)? else {
            return Ok(None);
        };
        if bounds.lo > value.hi || bounds.hi < value.lo {
            return Err("Inconsistent contour bounds".into());
        }
        if bounds.lo > value.lo {
            value.lo = bounds.lo;
        }
        if bounds.hi < value.hi {
            value.hi = bounds.hi;
        }
        info["distance"] = super::super::diagnostic::enclosure(value);
        if let (Term::Apply(_, l), Term::Apply(_, r)) = (left, right) {
            let (_, a, _) = self.anchor(l, vars)?;
            let (_, b, _) = self.anchor(r, vars)?;
            if a == b && a.lo == a.hi {
                info["time"] = json!(super::super::diagnostic::exact(&a.lo));
            } else if a != b {
                return Ok(None);
            }
        }
        Ok(Some(info))
    }

    pub(super) fn bounded_subset(
        &mut self,
        a: &Term,
        op: &str,
        b: &Term,
        vars: &Vars,
    ) -> Check<bool> {
        let (a, b) = match op {
            "⊆" => (a, b),
            "⊇" => (b, a),
            _ => return Ok(false),
        };
        let (Term::Apply(x, u), Term::Apply(y, v)) = (a, b) else {
            return Ok(false);
        };
        if !matches!(
            (x.as_str(), y.as_str()),
            ("@visible" | "@disk" | "@painted", "@disk")
                | ("@leftVisible" | "@leftDisk" | "@leftPainted", "@leftDisk")
        ) {
            return Ok(false);
        }
        let (id, t, _) = self.anchor(u, vars)?;
        let (other, s, _) = self.anchor(v, vars)?;
        if t.lo < int(0)
            || x.starts_with("@left") && t.lo.is_zero()
            || t != s
            || (t.lo != t.hi && !matches!((&u[1],&v[1]),(Term::Name(a),Term::Name(b)) if a==b))
        {
            return Ok(false);
        }
        let scene = self.evidence.points()?;
        if self
            .trace
            .span
            .as_ref()
            .is_none_or(|(_, depth)| *depth == 0)
            && scene.synchronized_subset(&id, &other, x != y, self.fuel) == Ok(true)
        {
            return Ok(true);
        }
        if matches!(x.as_str(), "@visible" | "@leftVisible") {
            return scene.clip_subset(&id, &other, &t, x == "@leftVisible", self.fuel);
        }
        Ok(false)
    }

    // Preserve the exact relative-motion solver for compatible circles only.
    // All other operands use the region algebra, including mixed scenes.
    pub(super) fn disk_relation(
        &mut self,
        a: &Term,
        op: &str,
        b: &Term,
        local: &Vars,
    ) -> Check<Option<Term>> {
        let Some(expr) = disk_relation(a, op, b) else {
            return Ok(None);
        };
        // A zero gap is valid even with intersecting disks. Only positive
        // non-strict thresholds reduce to center separation.
        if matches!(op, "≥" | ">=") && self.value(b, local)?.length()?.0 <= Q::zero() {
            return Ok(None);
        }
        if op == "∈" && uses_point(a) {
            return Ok(None);
        }
        let terms = match op {
            "∈" => std::slice::from_ref(b),
            "⊆" => &[a.clone(), b.clone()],
            _ => match a {
                Term::Apply(_, args) => args.as_slice(),
                _ => return Ok(None),
            },
        };
        for t in terms {
            let Some((id, _, _, _)) = object(t) else {
                return Ok(None);
            };
            let id = self.circle_id(id, local)?;
            if self.evidence.circles().and_then(|s| s.get(&id)).is_err() {
                return Ok(None);
            }
        }
        Ok(Some(expr))
    }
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
        let (p, q) = norm_terms(v, None);
        let velocity = call(p, "@speedCenter").is_some() || call(p, "@leftSpeedCenter").is_some();
        let left = call(p, "@leftCenter").or_else(|| call(p, "@leftSpeedCenter"));
        let Some([id, time]) = left
            .or_else(|| call(p, "@center"))
            .or_else(|| call(p, "@speedCenter"))
        else {
            return Ok(None);
        };
        let id = self.circle_id(id, local)?;
        let value = self.value(time, local)?;
        if self.evidence.points()?.shifted_circle(&id) || value.range()?.lo != value.range()?.hi {
            return Ok(None);
        }
        let time = value.exact()?.clone();
        let target = match q {
            Some(t) => coordinates(self.value(t, local)?)?,
            None => [Q::zero(), Q::zero()],
        };
        let (mut e, pixels) = self.value(rhs, local)?.length()?;
        let scene = self.evidence.circles()?;
        if !pixels {
            e *= &scene.scale;
        }
        let sample = if velocity {
            let (v, i) = scene.get(&id)?.velocity(&time, left.is_some())?;
            let d = artifact::sub(&v, &target);
            (artifact::dot(&d, &d), time, i)
        } else {
            scene.offset(&id, &time, &target, left.is_some())?
        };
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
        for (op, terms) in ops.iter().zip(terms.windows(2)) {
            let pair = ordered(&terms[0], op, &terms[1]);
            let result = self.cycle_bound(name, end, closed, pair, local)?;
            if result != Some(true) {
                return Ok(result);
            }
        }
        Ok(Some(true))
    }

    fn cycle_bound(
        &mut self,
        name: &str,
        end: &Q,
        closed: bool,
        (lhs, op, rhs): (&Term, &str, &Term),
        local: &Vars,
    ) -> Check<Option<bool>> {
        if let Some(expr) = self.disk_relation(lhs, op, rhs, local)? {
            return self.circle_cycle(name, end, closed, &expr, local);
        }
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
        let (p, q) = norm_terms(v, Some(name));
        for term in [Some(p), q].into_iter().flatten() {
            if let Some([id, _]) = call(term, "@center").or_else(|| call(term, "@speedCenter")) {
                let id = self.circle_id(id, local)?;
                if self.evidence.points()?.shifted_circle(&id) {
                    return Ok(None);
                }
            }
        }
        // Center velocity is constant on each right-open linear segment.
        // A closed period adds the reset value, already checked at zero.
        if let Some([id, t]) = call(v, "@speedCenter") {
            if radial.is_some() {
                return Err("Unsupported radial velocity expression".into());
            }
            let id = self.moving_id(id, t, name, end, local)?;
            let scene = self.evidence.circles()?;
            let circle = scene.get(&id)?;
            let (mut e, pixels) = self.value(rhs, local)?.length()?;
            if !pixels {
                e *= &scene.scale
            }
            self.charge(32 * circle.times.len())?;
            for u in circle
                .times
                .iter()
                .take(circle.times.len().saturating_sub(1).max(1))
            {
                let t = u * end;
                let (v, i) = circle.velocity(&t, false)?;
                if !self.compare_center(&id, (artifact::dot(&v, &v), t.clone(), i), op, &e)? {
                    self.witness[name] = json!(show(&t));
                    self.detail["velocity"] = json!(v.each_ref().map(show));
                    return Ok(Some(false));
                }
            }
            return Ok(Some(true));
        }
        let Some((id, t)) = center(p) else {
            return Ok(None);
        };
        let id = self.moving_id(id, t, name, end, local)?;
        let scene = self.evidence.circles()?;
        let (limit, pixels) = self.value(rhs, local)?.length()?;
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
pub(super) fn disk_relation(a: &Term, op: &str, b: &Term) -> Option<Term> {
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
            limit = apply("+", vec![limit, apply("@gap", vec![g.clone()])]);
        }
        Some(compare(
            distance(p, q),
            if matches!(op, "≥" | ">=") {
                "≥"
            } else {
                ">"
            },
            limit,
        ))
    };
    match op {
        "=" | "==" if call(b, "@empty").is_some() => apart(call(a, "∩")?, None),
        ">" | "≥" | ">=" => apart(call(a, "dist")?, Some(b)),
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

fn object(t: &Term) -> Option<(&Term, &Term, bool, bool)> {
    let left_speed = call(t, "@leftVelocity");
    if let Some([id, time]) = left_speed.or_else(|| call(t, "@velocity")) {
        return Some((id, time, left_speed.is_some(), true));
    }
    let left = call(t, "@leftDisk");
    let [id, time] = left.or_else(|| call(t, "@disk"))? else {
        return None;
    };
    Some((id, time, left.is_some(), false))
}

impl Eval<'_> {
    pub(super) fn object_comparison(
        &mut self,
        lhs: &Term,
        op: &str,
        rhs: &Term,
        local: &Vars,
    ) -> Check<Option<bool>> {
        use super::super::points::state::{Instant, Limit};
        let (a, b, limit) = match op {
            "=" | "==" | "≈" => (
                lhs,
                rhs,
                if op == "≈" {
                    Limit::Approx
                } else {
                    Limit::Exact
                },
            ),
            "≤" | "<=" => {
                let Some([v]) = call(lhs, "norm") else {
                    return Ok(None);
                };
                let Some((a, b)) = difference(v) else {
                    return Ok(None);
                };
                if object(a).is_none() || object(b).is_none() {
                    return Ok(None);
                }
                let (limit, pixels) = self.value(rhs, local)?.length()?;
                (a, b, Limit::Geometry(limit, pixels))
            }
            _ => return Ok(None),
        };
        if let (Some((t, left)), Some((u, right))) = (frame(a), frame(b)) {
            if self.scope != Scope::Artifact || matches!(limit, Limit::Geometry(..)) {
                return Err("Compare composited frames with = or ≈ in an artifact claim".into());
            }
            let times = [
                Instant(self.value(t, local)?.exact()?.clone(), left),
                Instant(self.value(u, local)?.exact()?.clone(), right),
            ];
            self.trace.object("svg");
            let (result, summary) = self.evidence.points()?.compare_frames(
                times,
                matches!(limit, Limit::Approx),
                self.fuel,
                &mut self.trace,
            )?;
            if self.state_checks.len() < 64 {
                self.state_checks.push(summary);
            }
            if let Some(reason) = result {
                self.detail = reason;
                return Ok(Some(false));
            }
            return Ok(Some(true));
        }
        let (Some((a, t, left, velocity)), Some((b, u, right, other_velocity))) =
            (object(a), object(b))
        else {
            return Ok(None);
        };
        if velocity != other_velocity {
            return Err("Compare two positions or two velocities".into());
        }
        if velocity && matches!(limit, Limit::Approx) {
            return Err("Give an explicit velocity tolerance with ‖@id′(0)-@id′(T⁻)‖ ≤ e".into());
        }
        let id = self.circle_id(a, local)?;
        if id != self.circle_id(b, local)? {
            return Err("Compare two states of the same SVG object".into());
        }
        let times = [
            Instant(self.value(t, local)?.exact()?.clone(), left),
            Instant(self.value(u, local)?.exact()?.clone(), right),
        ];
        let (result, summary) = self.evidence.points()?.compare_states(
            &id,
            times,
            limit,
            velocity,
            self.fuel,
            &mut self.trace,
        )?;
        if self.state_checks.len() < 64 {
            self.state_checks.push(summary);
        }
        if let Some(reason) = result {
            self.detail = reason;
            return Ok(Some(false));
        }
        Ok(Some(true))
    }
}
