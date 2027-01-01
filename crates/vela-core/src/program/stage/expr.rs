use super::*;

fn property(key: &Expr) -> Option<Cow<'_, str>> {
    match &key.kind {
        E::Str(s) => Some(Cow::Borrowed(s)),
        E::Num(n) => Some(Cow::Owned(n.to_string())),
        _ => None,
    }
}

impl<'a> Pass<'a> {
    pub(super) fn expr(&mut self, e: &'a Expr) -> Result<Fact<'a>> {
        self.visit(e.at)?;
        let value = stacker::maybe_grow(192 * 1024, 2 * 1024 * 1024, || self.value(e))?;
        let value = self.current(value);
        if let (Some(i), Some(trace)) = (value.fields, &mut self.test_reads) {
            let site = self.active.get(trace.depth).map_or(e.at, |call| call.at);
            trace.objects.push((site, i));
        }
        if self.audio.is_some() {
            self.check_wave_capture(value.deps, e.at)?;
        }
        self.remember(e.at, value.deps);
        self.bounds.insert((self.file, e.at), value.bound);
        Ok(value)
    }
    fn selected(&mut self, e: &'a Expr, test: Deps) -> Result<Fact<'a>> {
        let saved = self.guard;
        self.guard |= test.inputs();
        let result = self.expr(e);
        self.guard = saved;
        result
    }
    fn value(&mut self, e: &'a Expr) -> Result<Fact<'a>> {
        let mut deps = Deps::default();
        Ok(match &e.kind {
            E::Id(key) => {
                if let Some(v) = self.lookup(key) {
                    // A local function with a familiar spelling has arbitrary
                    // semantics. Never replace it with an SVG builtin.
                    if self.audio.is_none()
                        && matches!(key.as_str(), "keyframes" | "rotate" | "time")
                    {
                        self.result.motion_shadow.get_or_insert((self.file, e.at));
                    }
                    return Ok(v);
                }
                match key.as_str() {
                    "time" => Fact::from(if self.audio.is_some() {
                        Deps::SAMPLE_TIME
                    } else {
                        Deps::TIME
                    })
                    .bounded(Bound {
                        lo: true,
                        hi: false,
                    }),
                    "state" => {
                        self.result.keys = None;
                        Fact::from(Deps::STATE)
                    }
                    vela_stdlib::binding::INPUT => Fact::from(Deps::LIBRARY),
                    "viewport" => Fact::from(Deps::VIEWPORT),
                    _ if self.guard.dynamic()
                        && !self.globals.has(key)
                        && !crate::svg::native_tag(key) =>
                    {
                        return Err(self.error(
                            e.at,
                            "E_NAME",
                            format!("Undefined name {key} in observation branch"),
                        ))
                    }
                    _ => Fact::default(),
                }
            }
            // Keep the lexical scope but defer traversal of the body until
            // instantiation, including for callbacks transported in containers.
            E::Fragment(block) => Fact::kind(Kind::Function(Function {
                is_macro: false,
                name: "fragment",
                scope: self.scope,
                file: self.file,
                at: e.at,
                params: &[],
                body: FunctionBody::Fragment(block),
            })),
            E::Lambda(name, params, b) => {
                let body = match b {
                    Body::Block(b) => FunctionBody::Block(b),
                    Body::Expr(e) => FunctionBody::Expr(e),
                };
                Fact::kind(Kind::Function(Function {
                    is_macro: false,
                    name,
                    scope: self.scope,
                    file: self.file,
                    at: e.at,
                    params,
                    body,
                }))
            }
            E::New(_, args) | E::Array(args) | E::Template(args) => {
                let mut fixed = true;
                let mut object = Object::default();
                let mut spread = Vec::new();
                for (i, arg) in args.iter().enumerate() {
                    let a = self.expr(arg)?;
                    deps |= a.deps;
                    if let E::New(name, _) = &e.kind {
                        let item = self.item(a, arg.at)?;
                        object.unknown = if name == "Map" {
                            self.member(item, Some("1"), arg.at)?
                        } else {
                            Some(item)
                        };
                    } else if matches!(e.kind, E::Array(_)) {
                        if matches!(arg.kind, E::Spread(_)) {
                            fixed &= !a.deps.dynamic() || matches!(a.kind, Kind::Array);
                            spread.push(
                                self.member(a, None, arg.at)?
                                    .unwrap_or_else(|| Fact::from(a.deps)),
                            );
                        } else if spread.is_empty() {
                            object.members.insert(Cow::Owned(i.to_string()), a);
                        } else {
                            spread.push(a);
                        }
                    }
                }
                if !spread.is_empty() {
                    object.unknown = Some(self.merge(&spread, e.at)?);
                }
                if matches!(e.kind, E::Template(_)) {
                    Fact::from(deps)
                } else {
                    let v = if fixed && matches!(e.kind, E::Array(_)) {
                        Fact::kind(Kind::Array).with(deps)
                    } else if matches!(e.kind, E::New(_, _)) {
                        Fact::kind(Kind::Collection).with(deps)
                    } else {
                        Fact::from(deps)
                    };
                    self.allocate(v, object)
                }
            }
            E::Object(fields) => {
                let mut object = Object::default();
                let mut unknown = Vec::new();
                for (k, v) in fields {
                    if let Some(k) = k {
                        deps |= self.expr(k)?.deps;
                    }
                    let value = self.expr(v)?;
                    deps |= value.deps;
                    if let Some(name) = k.as_ref().and_then(property) {
                        object.members.insert(name, value);
                    } else if k.is_none() {
                        if let Some(id) = value.fields {
                            let source = &self.objects[id];
                            if source.targets.is_empty() {
                                object.members.extend(source.members.clone());
                                unknown.extend(source.unknown);
                            } else {
                                unknown.extend(self.member(value, None, v.at)?);
                            }
                        }
                    } else {
                        unknown.push(value);
                    }
                }
                if !unknown.is_empty() {
                    object.unknown = Some(self.merge(&unknown, e.at)?);
                }
                self.allocate(Fact::from(deps), object)
            }
            E::Get(base, key, _) => {
                let k = string(key);
                if id(base) == Some("state") && self.resolve("state").is_none() {
                    if let Some(key) = k {
                        if let Some(keys) = &mut self.result.keys {
                            keys.insert(key.to_owned());
                        }
                        self.remember(base.at, Deps::STATE);
                        return Ok(Fact::from(Deps::STATE));
                    }
                }
                let src = self.expr(base)?;
                deps = src.deps | self.expr(key)?.deps;
                let name = property(key);
                if matches!(src.kind, Kind::Namespace) {
                    let value = self.member(src, name.as_deref(), e.at)?;
                    if let (None, Some(key)) = (value, &name) {
                        return Err(self.error(
                            e.at,
                            "E_EXPORT",
                            format!("Module does not export {key}"),
                        ));
                    }
                    return Ok(value.unwrap_or_default().with(deps));
                }
                let array = matches!(src.kind, Kind::Array);
                let builtin = (array && k.is_some_and(|key| key.parse::<usize>().is_err()))
                    || matches!(src.kind, Kind::Collection);
                let mut value = if let (true, Some(receiver)) = (builtin, src.fields) {
                    Fact::kind(Kind::Method { receiver, array }).with(deps)
                } else {
                    self.member(src, name.as_deref(), e.at)?
                        .map_or_else(|| Fact::from(deps), |v| v.with(deps))
                };
                match (src.kind, k) {
                    (Kind::Array, Some("length"))
                    | (Kind::Timeline { .. }, Some("progress" | "active"))
                    | (
                        Kind::Timeline {
                            fixed_duration: true,
                        },
                        Some("time"),
                    ) => value.bound = Bound::FIXED,
                    _ => (),
                }
                value
            }
            E::Named(_, inner) | E::Chain(inner) | E::Spread(inner) | E::Group(inner) => {
                self.expr(inner)?
            }
            E::Unary(op, arg) => {
                if *op == Op::Typeof
                    && id(arg).is_some_and(|k| self.lookup(k).is_none() && !self.globals.has(k))
                {
                    return Ok(Fact::default());
                }
                let v = self.expr(arg)?;
                Fact::from(v.deps).bounded(match op {
                    Op::Sub => v.bound.neg(),
                    Op::Add => v.bound,
                    _ => Bound::FIXED,
                })
            }
            E::Binary(op, x, y) => {
                let a = self.expr(x)?;
                let b = if matches!(op, Op::And | Op::Or | Op::Coalesce) {
                    let old = std::mem::replace(&mut self.optional, self.scopes.len());
                    let b = self.selected(y, a.deps)?;
                    self.optional = old;
                    b
                } else {
                    self.expr(y)?
                };
                deps = a.deps | b.deps;
                let bounds = match op {
                    Op::Add => a.bound.either(b.bound),
                    Op::Sub => a.bound.either(b.bound.neg()),
                    Op::Rem if b.bound.finite() => Bound::FIXED,
                    Op::Div if b.deps.dynamic() => Bound::OPEN,
                    Op::Pow if b.deps.dynamic() || matches!(y.kind, E::Unary(Op::Sub, _)) => {
                        Bound::OPEN
                    }
                    Op::Mul | Op::Div | Op::Pow | Op::Rem
                        if !a.bound.finite() || !b.bound.finite() =>
                    {
                        Bound::OPEN
                    }
                    Op::And | Op::Or | Op::Coalesce => return self.merge(&[a, b], e.at),
                    _ => Bound::FIXED,
                };
                Fact::from(deps).bounded(bounds)
            }
            E::Choose(t, x, y) => {
                let test = self.expr(t)?.deps;
                let (a, b) = self.alternatives(e.at, |pass, first| {
                    pass.selected(if first { x } else { y }, test)
                })?;
                self.merge(&[a, b], e.at)?.with(test)
            }
            E::Call(f, args, _) => self.call(f, args, e.at)?,
            E::Assign(op, lhs, rhs) => {
                let v = self.expr(rhs)?;
                self.mutate(lhs, v, e.at, *op)?
            }
            E::Update(op, lhs, _) => self.mutate(lhs, Fact::default(), e.at, *op)?,
            E::Null | E::Bool(_) | E::Num(_) | E::Str(_) | E::Bare(..) | E::Units(_) => {
                Fact::kind(Kind::Scalar)
            }
            E::ArrayPattern(_)
            | E::ObjectPattern(_)
            | E::Default(..)
            | E::Attrs(_)
            | E::Rest(_) => Fact::from(Deps::UNKNOWN),
        })
    }

    fn write(&mut self, target: &Expr, at: usize) -> Result<Deps> {
        let mut base = target;
        while let E::Get(x, _, _) | E::Group(x) = &base.kind {
            base = x;
        }
        let mut deps = self.guard | Deps::WRITE;
        if let Some(k) = id(base) {
            if let Some(owner) = self.resolve(k) {
                if self.scopes[owner].function != self.function {
                    deps |= Deps::EFFECT;
                    if let Some(call) = self.active.last_mut() {
                        call.write.get_or_insert(at);
                    }
                }
            } else if matches!(k, "viewport" | vela_stdlib::binding::INPUT | "state") {
                return Err(self.error(
                    at,
                    "E_READONLY",
                    format!("{k} is a read-only observation input"),
                ));
            }
        }
        Ok(deps)
    }

    fn mutate(
        &mut self,
        mut target: &'a Expr,
        value: Fact<'a>,
        at: usize,
        op: Op,
    ) -> Result<Fact<'a>> {
        while let E::Group(inner) = &target.kind {
            target = inner;
        }
        let mut result = value.with(self.write(target, at)?);
        if let E::Get(object, key, _) = &target.kind {
            let object = self.expr(object)?;
            let index = self.expr(key)?;
            result.deps |= object.deps | index.deps;
            if matches!(object.kind, Kind::Array) && !index.bound.hi {
                return Err(self.invalid(
                    index.deps,
                    key.at,
                    "E_STAGE_BOUND",
                    "Observation-dependent array growth requires a fixed maximum index",
                ));
            }
            self.store(object, property(key), result, true, at)?;
        } else if let Some(k) = id(target) {
            if let Some(owner) = self.resolve(k) {
                let old = self.scopes[owner].vars[k];
                let next = if op == Op::Assign && owner >= self.optional && !self.guard.dynamic() {
                    result
                } else {
                    self.merge(&[old, result], at)?
                };
                result.deps |= old.deps;
                self.assign_cell(owner, k, next.with(Deps::LOCAL));
            }
        }
        Ok(result)
    }

    // A conditional or computed lookup may select several callback bodies.
    // Keep each lexical closure once, in source order, until invocation.
    pub(super) fn callback_set(
        &mut self,
        kinds: impl IntoIterator<Item = Kind<'a>>,
        at: usize,
    ) -> Result<Option<Kind<'a>>> {
        let mut targets = std::collections::BTreeMap::new();
        // An alternative may be a primitive recipe, which has no block.
        // Preserve that choice even when just one deferred body remains.
        let mut choice = false;
        for k in kinds {
            choice |= !matches!(k, Kind::Function(_));
            let funcs = match &k {
                Kind::Function(f) => std::slice::from_ref(f),
                Kind::Callbacks(i) => self.callbacks[*i].as_slice(),
                _ => continue,
            };
            for &f in funcs {
                targets.insert((f.file, f.at, f.scope), f);
            }
        }
        let Some(&first) = targets.values().next() else {
            return Ok(None);
        };
        let guarded = choice && matches!(first.body, FunctionBody::Fragment(_));
        if targets.len() == 1 && !guarded {
            return Ok(Some(Kind::Function(first)));
        }
        self.work += targets.len();
        self.visit(at)?;
        self.callbacks.push(targets.into_values().collect());
        Ok(Some(Kind::Callbacks(self.callbacks.len() - 1)))
    }
    fn callback(
        &mut self,
        kind: Kind<'a>,
        args: &[Fact<'a>],
        at: usize,
    ) -> Result<Option<Fact<'a>>> {
        match kind {
            Kind::Function(f) => self.invoke(f, args, at).map(Some),
            Kind::Callbacks(i) => self.invoke_choices(i, args, at).map(Some),
            _ => Ok(None),
        }
    }
    pub(super) fn sample_callback(&mut self, kind: Kind<'a>, at: usize) -> Result<()> {
        if !matches!(kind, Kind::Function(_) | Kind::Callbacks(_)) {
            return Ok(());
        }
        if self.audio.is_some() {
            return self.callback(kind, &[], at).map(|_| ());
        }
        self.audio = Some(Event {
            scopes: self.scopes.len(),
            objects: self.objects.len(),
            callbacks: self.callbacks.len(),
            ..Event::default()
        });
        let reads = self.test_reads.take();
        self.callback(kind, &[], at)?;
        self.test_reads = reads;
        let event = self.audio.take().unwrap();
        self.scopes.truncate(event.scopes);
        self.objects.truncate(event.objects);
        self.callbacks.truncate(event.callbacks);
        for ((scope, key), value) in event.cells {
            self.scopes[scope].vars.insert(key, value);
        }
        for (index, object) in event.saved {
            self.objects[index] = object;
        }
        Ok(())
    }
    pub(super) fn emit(&mut self, v: Fact<'a>, at: usize) -> Result<Deps> {
        let saved = self.guard;
        // A choice of recipes can change the event schedule. A time-varying
        // visual argument alone does not change the identity of its body.
        if matches!(v.kind, Kind::Callbacks(_)) {
            self.guard |= v.deps.inputs();
        }
        let result = self.callback(v.kind, &[], at)?.unwrap_or_default();
        self.guard = saved;
        Ok(v.deps | result.deps)
    }

    fn invoke_choices(&mut self, index: usize, args: &[Fact<'a>], at: usize) -> Result<Fact<'a>> {
        let mut results = Vec::new();
        for i in 0..self.callbacks[index].len() {
            results.push(self.invoke(self.callbacks[index][i], args, at)?);
        }
        self.merge(&results, at)
    }

    pub(super) fn invoke(
        &mut self,
        fun: Function<'a>,
        args: &[Fact<'a>],
        at: usize,
    ) -> Result<Fact<'a>> {
        let inputs = args.iter().fold(Deps::default(), |d, v| d | v.deps);
        let key = (fun.file, fun.at);
        if self.active.iter().any(|call| call.target == key) {
            if (self.guard | inputs).dynamic() {
                return Err(self.invalid(
                    inputs,
                    at,
                    "E_STAGE_BOUND",
                    "Cannot prove decreasing, bounded observation recursion. \
                     Use a fixed depth or an instance parameter",
                ));
            }
            return Ok(Fact::from(inputs | self.guard | Deps::LOCAL));
        }
        if self.active.len() >= 256 {
            return Err(self.error(
                at,
                "E_STAGE",
                "Observation analysis exceeded call depth 256",
            ));
        }
        self.active.push(CallSite {
            objects: self.objects.len(),
            dynamic: (self.guard | inputs).dynamic(),
            target: key,
            name: fun.name,
            caller: self.file,
            at,
            write: None,
        });
        let exits = std::mem::take(&mut self.exits);
        let saved = (self.file, self.scope, self.function, self.returns.take());
        self.file = fun.file;
        self.function = self.scopes.len();
        self.scope = self.new_scope(Some(fun.scope));
        for (i, p) in fun.params.iter().enumerate() {
            let value = if matches!(p.kind, E::Rest(_)) {
                let tail = self.merge(args.get(i..).unwrap_or_default(), at)?;
                self.array(Fact::kind(Kind::Array), tail)
            } else {
                args.get(i).copied().unwrap_or_default()
            };
            self.bind(p, value.with(Deps::LOCAL))?;
        }
        let collector = if fun.is_macro {
            None
        } else {
            self.collecting.take()
        };
        let boundary = self.fragment_boundary;
        if matches!(fun.body, FunctionBody::Fragment(_)) {
            self.fragment_boundary = Some(self.objects.len());
        }
        let v = match fun.body {
            FunctionBody::Block(b) | FunctionBody::Fragment(b) => {
                let effects = self.statements(b)?;
                self.returns.unwrap_or_default().with(effects)
            }
            FunctionBody::Expr(e) => self.expr(e)?,
            FunctionBody::External => {
                let effect = if (inputs | self.guard).dynamic() {
                    Deps::EFFECT
                } else {
                    Deps::RECORDED
                };
                Fact::from(inputs | effect)
            }
        };
        if self.audio.is_none()
            && ((self.guard | inputs | v.deps).dynamic()
                || matches!(fun.body, FunctionBody::Fragment(_)))
            && v.deps.0 & Deps::EFFECT.0 != 0
        {
            let site = self
                .active
                .last()
                .and_then(|call| call.write)
                .unwrap_or(fun.at);
            return Err(self.invalid(
                inputs | v.deps,
                site,
                "E_STAGE_EFFECT",
                "An observation function must not modify its captures or use external effects",
            ));
        }
        self.fragment_boundary = boundary;
        if !fun.is_macro {
            self.collecting = collector;
        }
        (self.file, self.scope, self.function, self.returns) = saved;
        self.active.pop();
        self.exits = exits;
        Ok(v)
    }

    fn call(&mut self, f: &'a Expr, args: &'a [Expr], at: usize) -> Result<Fact<'a>> {
        let callee = self.expr(f)?;
        let signature = match callee.kind {
            Kind::Function(f) => Some(crate::ir::TagParams::User(f.params)),
            Kind::Library(k) => {
                vela_stdlib::binding::tag(k, true).map(crate::ir::TagParams::Library)
            }
            _ => None,
        };
        let layout = signature
            .filter(|_| {
                args.iter().any(|e| matches!(e.kind, E::Named(..)))
                    && !args.iter().any(|e| matches!(e.kind, E::Spread(_)))
            })
            .map(|p| {
                p.complete_slots(&crate::ir::call_fields(args), None)
                    .map(|s| (p, s))
            })
            .transpose()?;
        let mut values = Vec::with_capacity(args.len());
        let mut deps = callee.deps;
        for e in args {
            let v = self.expr(e)?;
            deps |= v.deps;
            values.push(v);
        }
        if let Some((p, slots)) = layout {
            let mut ordered = vec![Fact::default(); p.len().max(args.len())];
            for (slot, v) in slots.into_iter().zip(values) {
                if p.attrs() && slot == (p.len() - 1).max(args.len()) {
                    ordered[p.len() - 1].deps |= v.deps;
                } else {
                    ordered[slot] = v;
                }
            }
            values = ordered;
        }
        if let Kind::Function(fun) = callee.kind {
            if self
                .active
                .last()
                .is_some_and(|call| call.target == (fun.file, fun.at))
                && super::bounds::decreasing(fun, args, &values)
            {
                return Ok(Fact::from(deps | self.guard | Deps::LOCAL));
            }
            return Ok(self.invoke(fun, &values, at)?.with(deps));
        }
        if let Kind::Callbacks(i) = callee.kind {
            return Ok(self.invoke_choices(i, &values, at)?.with(deps));
        }
        if matches!(callee.kind, Kind::Sampled)
            || matches!(callee.kind,Kind::Library(name) if vela_stdlib::binding::samples_callbacks(name))
        {
            // Wave constructors retain callbacks for later samples. Their
            // global clock belongs to the audio stream, even if the wave is
            // composed and named before the !sound statement.
            for value in values {
                self.sample_callback(value.kind, at)?;
            }
            return Ok(Fact::from(deps | Deps::LOCAL));
        }
        if let Kind::External = callee.kind {
            if (deps | self.guard).dynamic() {
                return Err(self.invalid(
                    deps,
                    at,
                    "E_STAGE_EFFECT",
                    "External calls require fixed arguments and construction-time control flow",
                ));
            }
            return Ok(Fact::from(deps | Deps::EFFECT));
        }
        let mut result = Fact::from(deps);
        match &f.kind {
            E::Id(name) if name == "timeline" => {
                let fixed_duration = if let Some(&v) = values.get(1) {
                    self.member(v, Some("duration"), at)?.unwrap_or(v).bound.hi
                } else {
                    false
                };
                result.kind = Kind::Timeline { fixed_duration };
            }
            E::Id(name) if name == "keyframes" => {
                let options = values.get(2).copied().unwrap_or_default();
                let easing = self
                    .member(options, Some("easing"), at)?
                    .unwrap_or_default();
                if let Some(easing) =
                    self.callback(easing.kind, &[Fact::from(deps).bounded(Bound::FIXED)], at)?
                {
                    if easing.deps.0 & Deps::ALL_EFFECTS.0 != 0 {
                        return Err(self.invalid(
                            deps | easing.deps,
                            args[2].at,
                            "E_STAGE_EFFECT",
                            "Use a pure easing function without random draws or captured writes",
                        ));
                    }
                    result.deps |= easing.deps;
                }
                if values
                    .get(1)
                    .is_some_and(|k| matches!(k.kind, Kind::Array) && !k.deps.dynamic())
                    && values.len() <= 2
                {
                    result.bound = Bound::FIXED;
                }
            }
            E::Get(base, key, _)
                if id(base) == Some("Array")
                    && self.resolve("Array").is_none()
                    && string(key) == Some("from") =>
            {
                if let Some(&source) = values.first() {
                    let length = self.member(source, Some("length"), at)?;
                    if source.deps.dynamic()
                        && !matches!(source.kind, Kind::Array)
                        && !length.is_some_and(|n| n.bound.hi)
                    {
                        return Err(self.invalid(
                            source.deps,
                            args[0].at,
                            "E_STAGE_BOUND",
                            "Array.from requires a fixed maximum collection length",
                        ));
                    }
                    let item = self.item(source, at)?;
                    let index = Fact::from(source.deps | Deps::LOCAL).bounded(Bound::FIXED);
                    let mapper = values.get(1).copied().unwrap_or_default();
                    let item = self
                        .callback(mapper.kind, &[item, index], at)?
                        .unwrap_or(item);
                    result.kind = Kind::Array;
                    result = self.array(result, item);
                }
            }
            E::Get(base, key, _)
                if id(base) == Some("Object")
                    && self.resolve("Object").is_none()
                    && string(key) == Some("values") =>
            {
                let item = self.item(values.first().copied().unwrap_or_default(), at)?;
                result.kind = Kind::Array;
                result = self.array(result, item);
            }
            E::Get(base, key, _) if id(base) == Some("Math") && self.resolve("Math").is_none() => {
                let arg = values.first().map_or(Bound::OPEN, |a| a.bound);
                match string(key) {
                    Some("min" | "max") => {
                        let min = string(key) == Some("min");
                        result.bound = Bound {
                            lo: if min {
                                values.iter().all(|v| v.bound.lo)
                            } else {
                                values.iter().any(|v| v.bound.lo)
                            },
                            hi: if min {
                                values.iter().any(|v| v.bound.hi)
                            } else {
                                values.iter().all(|v| v.bound.hi)
                            },
                        }
                    }
                    Some("sin" | "cos" | "atan" | "atan2" | "sign" | "tanh" | "asin" | "acos") => {
                        result.bound = Bound::FIXED
                    }
                    Some("ceil" | "floor" | "round" | "trunc" | "fround") => result.bound = arg,
                    Some("abs" | "sqrt") => {
                        result.bound = Bound {
                            lo: true,
                            hi: arg.finite(),
                        }
                    }
                    Some("random") => result.deps |= Deps::EFFECT,
                    _ => (),
                }
            }
            E::Get(base, key, _) => {
                let method = string(key).unwrap_or_default();
                if matches!(method, "repeat" | "padStart" | "padEnd")
                    && values.first().is_some_and(|a| !a.bound.hi)
                {
                    return Err(self.invalid(
                        values[0].deps,
                        args[0].at,
                        "E_STAGE_BOUND",
                        "String length needs a fixed observation bound",
                    ));
                }
                if method == "slice"
                    && matches!(args.get(1).map(|e|&e.kind),Some(E::Num(n)) if *n>=0. && n.is_finite())
                {
                    result.kind = Kind::Array;
                }
                result = self.method(base, method, callee, &values, result, at)?;
            }
            _ => result.deps |= Deps::LOCAL,
        }
        Ok(result)
    }
}

impl<'a> Pass<'a> {
    fn array(&mut self, result: Fact<'a>, item: Fact<'a>) -> Fact<'a> {
        self.allocate(result.with(item.deps), Object::array(item))
    }

    pub(super) fn item(&mut self, source: Fact<'a>, at: usize) -> Result<Fact<'a>> {
        Ok(self
            .member(source, None, at)?
            .unwrap_or_else(|| Fact::from(source.deps))
            .with(source.deps))
    }

    fn method(
        &mut self,
        base: &'a Expr,
        method: &str,
        callee: Fact<'a>,
        args: &[Fact<'a>],
        mut result: Fact<'a>,
        at: usize,
    ) -> Result<Fact<'a>> {
        let mut src = Fact::from(callee.deps);
        if let Kind::Method { receiver, array } = callee.kind {
            src.fields = Some(receiver);
            src.kind = if array { Kind::Array } else { Kind::Collection };
        }
        let bounded = matches!(src.kind, Kind::Array) || !src.deps.dynamic();
        let mut item = if matches!(method, "push" | "set" | "add" | "fill" | "clear" | "delete") {
            Fact::default()
        } else {
            self.item(src, at)?
        };
        let first = args.first().copied().unwrap_or_default();
        let index = Fact::from(src.deps | Deps::LOCAL).bounded(Bound::FIXED);
        if matches!(
            method,
            "sort"
                | "toSorted"
                | "map"
                | "flatMap"
                | "filter"
                | "reduce"
                | "every"
                | "forEach"
                | "some"
                | "find"
                | "findIndex"
        ) {
            let second = args.get(1).copied().unwrap_or(item);
            let params: &[Fact<'a>] = match method {
                "reduce" => &[second, item, index, src],
                "sort" | "toSorted" => &[item, item],
                _ => &[item, index, src],
            };
            if let Some(v) = self.callback(first.kind, params, at)? {
                result.deps |= v.deps;
                match method {
                    "map" => item = v,
                    "flatMap" => item = self.item(v, at)?,
                    "reduce" => result = self.merge(&[second, v], at)?.with(result.deps),
                    _ => (),
                }
            }
        }
        if crate::builtins::ARRAY_MUTATORS.contains(&method)
            || matches!(method, "set" | "add" | "delete" | "clear" | "copyWithin")
        {
            result.deps |= self.write(base, at)?;
            let incoming = match method {
                "push" | "unshift" => args,
                "splice" => args.get(2..).unwrap_or_default(),
                "set" => args.get(1..2).unwrap_or_default(),
                "add" | "fill" => args.get(0..1).unwrap_or_default(),
                _ => &[],
            };
            let mut changed = self.merge(incoming, at)?;
            if matches!(
                method,
                "unshift" | "splice" | "sort" | "reverse" | "shift" | "copyWithin"
            ) {
                changed = self.merge(&[changed, item], at)?;
            }
            let grow = matches!(method, "push" | "unshift" | "splice" | "set" | "add");
            self.store(src, None, changed.with(result.deps), grow, at)?;
        }
        match method {
            "concat" if src.fields.is_some() => {
                // Concatenation is shallow. Keep the identity of both deferred
                // recipes and mutable objects in the new array.
                let mut items = Vec::with_capacity(args.len() + 1);
                for &v in std::iter::once(&src).chain(args) {
                    if matches!(v.kind, Kind::Array) {
                        items.extend(self.member(v, None, at)?);
                    } else {
                        items.push(v);
                    }
                }
                let merged = self.merge(&items, at)?;
                result.kind = Kind::Array;
                result = self.array(result, merged);
            }
            "flat" | "flatMap" if src.fields.is_some() => {
                if method == "flat" {
                    // A supplied depth may be zero. Follow reachable array
                    // layers once, retaining alternatives for unknown depths.
                    let mut layer = item;
                    let mut seen = BTreeSet::new();
                    while matches!(layer.kind, Kind::Array) && seen.insert(layer.fields) {
                        layer = self.item(layer, at)?;
                        if args.is_empty() {
                            item = layer;
                            break;
                        }
                        item = self.merge(&[item, layer], at)?;
                    }
                }
                if bounded {
                    result.kind = Kind::Array;
                }
                result = self.array(result, item);
            }
            "reverse" | "sort" | "fill" | "copyWithin" | "set" | "add" => {
                result = src.with(result.deps)
            }
            "at" | "get" | "find" | "pop" | "shift" => result = item.with(result.deps),
            "map" | "filter" | "slice" | "toSorted" | "toReversed" | "splice" => {
                if bounded {
                    result.kind = Kind::Array;
                }
                result = self.array(result, item);
            }
            _ => (),
        }
        Ok(result.with(Deps::LOCAL))
    }
}
