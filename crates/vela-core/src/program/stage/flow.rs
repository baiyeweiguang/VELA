use super::*;

impl<'a> Pass<'a> {
    pub(super) fn bind(&mut self, target: &'a Expr, value: Fact<'a>) -> Result<()> {
        match &target.kind {
            E::Id(k) => {
                let mut binding = value;
                if let Kind::Function(f) = &mut binding.kind {
                    if f.name.is_empty() {
                        f.name = k;
                    }
                }
                self.define(k, binding);
            }
            E::Default(lhs, rhs) => {
                let default = self.expr(rhs)?;
                let joined = self.merge(&[value, default], target.at)?;
                self.bind(lhs, joined)?;
            }
            E::Attrs(x) | E::Rest(x) => self.bind(x, value)?,
            E::ObjectPattern(fields) => {
                for (key, binding) in fields {
                    let mut v = self
                        .member(value, key.as_ref().and_then(string), binding.at)?
                        .unwrap_or_else(|| Fact::from(value.deps))
                        .with(value.deps);
                    if let Some(k) = key {
                        v.deps |= self.expr(k)?.deps;
                    }
                    self.bind(binding, v)?;
                }
            }
            E::ArrayPattern(fields) => {
                for (i, binding) in fields.iter().enumerate() {
                    let Some(binding) = binding else { continue };
                    let item = self
                        .member(value, Some(&i.to_string()), binding.at)?
                        .unwrap_or_else(|| Fact::from(value.deps));
                    self.bind(binding, item.with(value.deps))?;
                }
            }
            _ => (),
        }
        Ok(())
    }
    pub(super) fn statements(&mut self, b: &'a Block) -> Result<Deps> {
        for &i in &b.declarations {
            let s = &b.code[i];
            if let S::Function {
                name,
                params,
                body,
                is_macro,
                external,
            } = &s.kind
            {
                self.define(
                    name,
                    Fact::kind(Kind::Function(Function {
                        is_macro: *is_macro,
                        name,
                        file: self.file,
                        scope: self.scope,
                        at: s.at,
                        params,
                        body: if *external {
                            FunctionBody::External
                        } else {
                            FunctionBody::Block(body)
                        },
                    })),
                );
            } else {
                for key in &s.names {
                    self.define(key, Fact::from(Deps::UNKNOWN));
                }
            }
        }
        let mut d = Deps::default();
        let incoming = self.guard;
        for s in &b.code {
            d |= self.statement(s)?;
            // After a conditional return, break or continue, reaching the
            // following statement depends on the condition too.
            self.guard |= self.exits;
        }
        self.guard = incoming;
        Ok(d)
    }
    fn nested(&mut self, b: &'a Block, extra: Deps) -> Result<Deps> {
        let saved = (self.scope, self.guard);
        self.scope = self.new_scope(Some(self.scope));
        self.guard |= extra.inputs();
        let deps = self.statements(b)?;
        (self.scope, self.guard) = saved;
        Ok(deps)
    }
    fn statement(&mut self, s: &'a Stmt) -> Result<Deps> {
        self.visit(s.at)?;
        let d = stacker::maybe_grow(192 * 1024, 2 * 1024 * 1024, || self.stmt(s))?;
        self.remember(s.at, d | self.guard);
        Ok(d)
    }
    fn child_value(&mut self, v: Fact<'a>) {
        let children = self.collecting.as_mut().unwrap();
        if self.guard.dynamic() {
            children.push(Fact::default());
        }
        children.push(v.with(self.guard));
    }
    fn child_block(&mut self, body: &'a Block, at: usize) -> Result<Fact<'a>> {
        let outer = self.collecting.replace(Vec::new());
        let deps = self.nested(body, Deps::default())?;
        let values = std::mem::replace(&mut self.collecting, outer).unwrap();
        let item = self.merge(&values, at)?;
        Ok(self.allocate(
            Fact::kind(Kind::Array).with(deps | item.deps),
            Object::array(item),
        ))
    }
    fn element(
        &mut self,
        tag: &'a str,
        fields: &'a [Field],
        body: Option<&'a Block>,
        at: usize,
    ) -> Result<Option<Deps>> {
        let factory = |fun: &Function| match fun.body {
            FunctionBody::Block(b) => b.fragment_factory(),
            FunctionBody::Expr(e) => matches!(e.kind, E::Fragment(_)),
            _ => false,
        };
        let binding = if let Some((ns, key)) = tag.split_once('.') {
            match self.lookup(ns) {
                Some(value) if matches!(value.kind, Kind::Namespace) => {
                    Some(self.member(value, Some(key), at)?.ok_or_else(|| {
                        self.error(at, "E_EXPORT", format!("Module does not export {key}"))
                    })?)
                }
                _ => None,
            }
        } else {
            self.lookup(tag)
        };
        let Some(callee) = binding else {
            return Ok(None);
        };
        use crate::ir::TagParams;
        let (fun, params) = match callee.kind {
            Kind::Library(name) => {
                let Some(params) = vela_stdlib::binding::tag(name, self.collecting.is_some())
                else {
                    if tag.contains('.') {
                        return Err(self.error(
                            at,
                            "E_FRAGMENT",
                            format!("'{tag}' cannot be used as an element here"),
                        ));
                    }
                    return Ok(None);
                };
                (None, TagParams::Library(params))
            }
            Kind::Function(fun) if matches!(fun.body, FunctionBody::Fragment(_)) => {
                return Ok(None)
            }
            Kind::Function(fun) if factory(&fun) => (Some(fun), TagParams::User(fun.params)),
            Kind::Function(fun) if !fun.is_macro && !crate::svg::markup_tag(tag, fields) => {
                (Some(fun), TagParams::User(fun.params))
            }
            Kind::External if self.collecting.is_some() => {
                return Err(self.error(
                    at,
                    "E_STAGE_EFFECT",
                    "Read external resources before constructing children",
                ));
            }
            Kind::Callbacks(i) if self.callbacks[i].iter().any(factory) => {
                return Err(self.error(
                    at,
                    "E_FRAGMENT",
                    "Use emit! for a computed choice of elements",
                ));
            }
            _ => return Ok(None),
        };
        self.work += params.len();
        self.visit(at)?;
        let args_only = crate::ir::arguments_only(fields);
        let slots = params
            .slots(&args_only, body.map(|_| at))
            .map_err(|mut e| {
                e.file = Some(self.file);
                e
            })?;
        let mut args = vec![Fact::default(); slots.iter().max().map_or(0, |&i| i + 1)];
        let mut keys = Deps::default();
        let mut iter = slots.iter();
        for field in fields {
            if let Some(key) = field.placement() {
                keys |= self.expr(key)?.deps;
                continue;
            }
            let slot = *iter.next().unwrap();
            let (Field::Arg(e) | Field::Named(_, _, e) | Field::Spread(e)) = field;
            let v = self.expr(e)?;
            if matches!(field, Field::Spread(_)) {
                args.resize(args.len().max(params.len()), Fact::default());
                for a in &mut args {
                    a.deps |= v.deps;
                }
            } else if params.attrs() && slot == (params.len() - 1).max(args_only.len()) {
                args[params.len() - 1].deps |= v.deps;
            } else {
                args[slot] = v;
            }
        }
        if let Some(b) = body {
            args[slots[args_only.len()]] = self.child_block(b, at)?;
        }
        let recipe = match fun {
            Some(f) => {
                // Evaluating arguments and collecting the child block have
                // already happened in the caller. Passing their results does
                // not perform those effects again inside a dynamic wrapper.
                let mut effects = Deps::default();
                for arg in &mut args {
                    effects.0 |= arg.deps.0 & Deps::ALL_EFFECTS.0;
                    arg.deps.0 &= !Deps::ALL_EFFECTS.0;
                }
                self.invoke(f, &args, at)?.with(effects)
            }
            None => Fact::from(args.iter().fold(Deps::default(), |d, v| d | v.deps)),
        };
        if self.collecting.is_some() || !matches!(recipe.kind, Kind::Scalar) {
            self.result.child_calls.insert((self.file, at));
        }
        if self.collecting.is_some() {
            self.child_value(recipe);
            return Ok(Some(
                keys | callee.deps
                    | recipe.deps
                    | args.iter().fold(Deps::default(), |d, v| d | v.deps),
            ));
        }
        Ok(Some(keys | callee.deps | self.emit(recipe, at)?))
    }

    fn stmt(&mut self, s: &'a Stmt) -> Result<Deps> {
        let mut d = Deps::default();
        match &s.kind {
            S::Declare { mutable, bindings } => {
                for (name, init) in bindings {
                    let mut value = if let Some(e) = init {
                        self.expr(e)?
                    } else {
                        Fact::default()
                    };
                    d |= value.deps;
                    if *mutable || !self.active.is_empty() {
                        value.deps |= Deps::LOCAL;
                    }
                    self.bind(name, value.with(self.guard))?;
                }
            }
            S::Expr(e) | S::Literal(_, _, e) => d = self.expr(e)?.deps,
            S::Block(b) => d = self.nested(b, Deps::default())?,
            S::Seed(v) => {
                if let Some(e) = v {
                    d = self.expr(e)?.deps;
                }
                if (d | self.guard).dynamic() {
                    return Err(self.invalid(
                        d,
                        s.at,
                        "E_STAGE",
                        "A random seed must be fixed when the instance is constructed",
                    ));
                }
                d |= Deps::EFFECT;
            }
            S::Continue | S::Break => self.exits |= self.guard,
            S::Return(value) => {
                self.exits |= self.guard;
                let v = if let Some(e) = value {
                    self.expr(e)?
                } else {
                    Fact::default()
                }
                .with(self.guard);
                self.returns = Some(if let Some(r) = self.returns {
                    self.merge(&[r, v], s.at)?
                } else {
                    v
                });
                d = v.deps;
            }
            S::If(cond, yes, no) => {
                let test = self.expr(cond)?.deps;
                let (a, b) = self.alternatives(s.at, |pass, first| {
                    if first {
                        pass.nested(yes, test)
                    } else if let Some(no) = no {
                        pass.nested(no, test)
                    } else {
                        Ok(Deps::default())
                    }
                })?;
                d = test | a | b;
            }
            S::Switch(value, cases, body) => {
                d = self.expr(value)?.deps;
                let optional = std::mem::replace(&mut self.optional, self.scopes.len());
                for (e, _) in cases {
                    if let Some(e) = e {
                        d |= self.expr(e)?.deps;
                    }
                }
                d |= self.nested(body, d)?;
                self.optional = optional;
            }
            S::Loop {
                kind,
                init,
                cond,
                update,
                body,
            } => {
                let saved = self.scope;
                self.scope = self.new_scope(Some(saved));
                if let Some(init) = init {
                    d |= self.statement(init)?;
                }
                let enclosing = self.test_reads.replace(TestReads {
                    depth: self.active.len(),
                    objects: Vec::new(),
                });
                let test = if let Some(e) = cond {
                    self.expr(e)?
                } else {
                    Fact::default()
                };
                let reads = std::mem::replace(&mut self.test_reads, enclosing).unwrap();
                let before = self.work;
                d |= test.deps;
                let optional = std::mem::replace(&mut self.optional, self.scopes.len());
                for e in update {
                    d |= self.expr(e)?.deps;
                }
                if let Some(init) = init {
                    if *kind == LoopKind::ForOf {
                        if let S::Declare { bindings, .. } = &init.kind {
                            let item = self.item(test, s.at)?;
                            for (pattern, _) in bindings {
                                self.bind(pattern, item.with(Deps::LOCAL))?;
                            }
                        }
                    }
                    for key in &init.names {
                        if let Some(v) = self.lookup(key) {
                            self.define(key, v.with(d | Deps::LOCAL));
                        }
                    }
                }
                let exits = std::mem::take(&mut self.exits);
                let contents = self.nested(body, d)?;
                self.optional = optional;
                let changed = reads
                    .objects
                    .into_iter()
                    .filter_map(|(at, i)| (self.objects[i].written > before).then_some(at))
                    .collect::<BTreeSet<_>>();
                let control = std::mem::replace(&mut self.exits, exits);
                // A loop can also acquire an observation through a write
                // to its test variables or an early exit in the body.
                if (d | self.guard | control).dynamic()
                    || (contents.dynamic()
                        && (!changed.is_empty()
                            || cond.as_ref().is_some_and(|e| !self.fixed_names(e))))
                {
                    let bounded = if *kind == LoopKind::ForOf {
                        (!test.deps.dynamic() || matches!(test.kind, Kind::Array)
                            || test.deps.state() && cond.as_ref().is_some_and(|e| matches!(&e.kind,
                                E::Get(obj, _, _) if id(obj)==Some("state") && self.lookup("state").is_none())))
                            && !self.grew(test, before)
                            && cond
                                .as_ref()
                                .is_some_and(|source| super::bounds::stable_iteration(source, body))
                    } else {
                        self.bounded_loop(*kind, init.as_deref(), cond, update, body, &changed)
                    };
                    if !bounded && self.result.metered_loop.is_none() {
                        self.result.metered_loop = Some(self.invalid(
                            if (d | control | self.guard).dynamic() {
                                d | control
                            } else {
                                contents
                            },
                            cond.as_ref().map_or(s.at, |c| c.at),
                            "E_STAGE_BOUND",
                            "Cannot prove a finite observation loop. Use a fixed collection, \
                             a parameter, or set a finite step budget",
                        ));
                    }
                }
                d |= contents;
                self.scope = saved;
            }
            S::Setting(Directive::Emit, fields, _) => {
                let [Field::Arg(e), ..] = fields.as_slice() else {
                    return Err(self.error(
                        s.at,
                        "E_FRAGMENT",
                        "Expected !emit followed by a fragment",
                    ));
                };
                let value = self.expr(e)?;
                if self.collecting.is_some() {
                    self.child_value(value);
                    d = value.deps;
                } else {
                    d = self.emit(value, s.at)?;
                }
                if let Some(e) = fields.get(1).and_then(Field::placement) {
                    d |= self.expr(e)?.deps;
                }
            }
            S::Element(_, fields, child) | S::Setting(_, fields, child) => {
                if let S::Element(tag, _, _) = &s.kind {
                    if let Some(deps) = self.element(tag, fields, child.as_ref(), s.at)? {
                        return Ok(deps);
                    }
                }
                let sink = match &s.kind {
                    S::Element(name, _, _) => vela_stdlib::binding::sink(name),
                    S::Setting(d, _, _) => vela_stdlib::binding::sink(d.as_str()),
                    _ => None,
                };
                let duration = matches!(s.kind, S::Setting(Directive::Duration, _, None));
                let source = sink.and_then(|sink| {
                    fields
                        .iter()
                        .rposition(|f| matches!(f, Field::Arg(_)))
                        .map(|i| (i, sink.reader()))
                });
                for (i, f) in fields.iter().enumerate() {
                    let (Field::Arg(e) | Field::Named(_, _, e) | Field::Spread(e)) = f;
                    // The source expression runs at construction.
                    // Only the PCM reader runs on the sample clock.
                    let v = self.expr(e)?;
                    if let Some((_, reader)) = source.filter(|(slot, _)| *slot == i) {
                        if self.fragment_boundary.is_some() && v.deps.0 & Deps::ALL_EFFECTS.0 != 0 {
                            return Err(self.invalid(
                                v.deps,
                                e.at,
                                "E_STAGE_EFFECT",
                                "A fragment must construct its waveform without side effects",
                            ));
                        }
                        self.check_wave_capture(v.deps | self.guard, e.at)?;
                        let callback = self.member(v, Some(reader), e.at)?.unwrap_or_default();
                        self.sample_callback(callback.kind, e.at)?;
                        continue;
                    }
                    // A packaged program can validate literal lengths before
                    // host parameters or module initializers are available.
                    if duration && i == 0 {
                        let literal = match &e.kind {
                            E::Num(n) => Some(crate::Value::Num(*n)),
                            E::Str(s) => Some(crate::Value::Str(s.to_string())),
                            _ => None,
                        };
                        if let Some(v) = literal {
                            crate::time::checked_duration(&v, e.at).map_err(|mut error| {
                                error.file = Some(self.file);
                                error
                            })?;
                        }
                    }
                    if duration && v.deps.0 & Deps::ALL_EFFECTS.0 != 0 {
                        return Err(self.invalid(
                            v.deps,
                            e.at,
                            "E_STAGE",
                            "Work duration requires fixed values or parameters",
                        ));
                    }
                    if (sink.is_some() || duration) && (v.deps | self.guard).dynamic() {
                        let message = if sink.is_some() {
                            "Sound track, begin and duration must be fixed at instantiation"
                        } else {
                            "The work duration must be fixed at instantiation"
                        };
                        return Err(self.invalid(v.deps, e.at, "E_STAGE", message));
                    }
                    d |= v.deps;
                }
                if self.collecting.is_some() && matches!(s.kind, S::Element(..)) {
                    // XML fields are read now; nested XML content belongs to
                    // the eventual emission, not construction of the list.
                    let value = match child {
                        Some(body) => Fact::kind(Kind::Function(Function {
                            is_macro: false,
                            name: "fragment",
                            file: self.file,
                            scope: self.scope,
                            at: s.at,
                            params: &[],
                            body: FunctionBody::Fragment(body),
                        })),
                        None => Fact::default(),
                    };
                    self.child_value(value.with(d));
                } else if let Some(b) = child {
                    d |= self.nested(b, Deps::default())?;
                }
            }
            _ => (),
        }
        Ok(d)
    }
}
