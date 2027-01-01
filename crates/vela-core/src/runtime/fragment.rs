//! A fragment is an immutable recipe. Creating it captures lexical cells;
//! emission gets fresh locals, a trace frame and the caller's remaining budget.
use crate::ir::{Block, Expr, ExprKind as E, Field};
use crate::{svg, Env, Error, Execution, Flow, Node, Result, Value};
use std::rc::Rc;

#[derive(Debug)]
pub struct Fragment {
    pub(super) recipe: std::cell::RefCell<Option<Box<(usize, Expr, Env)>>>,
    name: String,
    file: usize,
    at: usize,
    call: (usize, usize),
    content: Content,
}

#[derive(Debug)]
enum Content {
    Body(Block, Env),
    Primitive(Box<Node>, svg::Fields, Option<(Block, Env)>),
    Library(vela_stdlib::binding::Emitter<Execution>, Vec<Value>),
}

impl Execution {
    pub(super) fn deferred(
        &mut self,
        name: &str,
        args: Vec<Value>,
        at: usize,
        emit: vela_stdlib::binding::Emitter<Self>,
    ) -> Result<Value> {
        self.budget.charge(at, 1, 160 + args.len() * 64)?;
        Ok(Value::Fragment(Rc::new(Fragment {
            recipe: Default::default(),
            name: name.into(),
            file: self.file,
            at,
            call: (self.file, at),
            content: Content::Library(emit, args),
        })))
    }

    fn tag_binding(&mut self, env: &Env, name: &str, at: usize) -> Result<Option<Value>> {
        if let Some((alias, key)) = name.split_once('.') {
            if let Some((_, value, _)) = env.lookup(alias) {
                if self.is_namespace(&value) {
                    let module = env.get(alias, at)?;
                    return self.get(&module, key, at).map(Some);
                }
            }
            return Err(Error::new(
                at,
                "E_NAME",
                format!("Unknown qualified call {name}"),
            ));
        }
        Ok(env.lookup(name).map(|(_, v, _)| v))
    }
    pub(super) fn argument_origin(&self, env: &Env, expr: &Expr) -> (usize, usize) {
        expr.ident()
            .and_then(|k| env.origin(k))
            .unwrap_or((self.file, expr.at))
    }

    /// Record literal key sites without re-evaluating computed expressions.
    /// An unknown key or spread may replace any preceding field.
    fn record_argument_sites(&mut self, expr: &Expr, value: &Value) {
        fn ungroup(mut e: &Expr) -> &Expr {
            while let E::Group(inner) = &e.kind {
                e = inner
            }
            e
        }
        let E::Object(items) = &ungroup(expr).kind else {
            return;
        };
        let mut sites = std::collections::HashMap::new();
        for (key, item) in items {
            match key {
                Some(k) => {
                    if let E::Str(name) = &k.kind {
                        sites.insert(name.to_string(), (self.file, k.at));
                    } else {
                        sites.clear()
                    }
                }
                None => {
                    let spread = ungroup(item);
                    let E::Object(fields) = &spread.kind else {
                        sites.clear();
                        continue;
                    };
                    for (key, _) in fields {
                        if let Some(Expr {
                            kind: E::Str(name), ..
                        }) = key
                        {
                            sites.insert(name.to_string(), (self.file, spread.at));
                        } else {
                            sites.clear()
                        }
                    }
                }
            }
        }
        self.remember_attributes(value, sites);
    }

    pub(super) fn fragment(&mut self, body: &Block, env: &Env, at: usize) -> Result<Value> {
        self.budget.charge(at, 1, 160)?;
        let (name, caller) = self
            .stack
            .last()
            .cloned()
            .unwrap_or_else(|| ("fragment".into(), at));
        Ok(Value::Fragment(Rc::new(Fragment {
            recipe: Default::default(),
            name,
            file: self.file,
            at,
            call: (self.call_files.last().copied().unwrap_or(self.file), caller),
            content: Content::Body(body.clone(), env.clone()),
        })))
    }

    pub(super) fn primitive_fragment(
        &mut self,
        name: &str,
        params: &[Expr],
        env: &Env,
        at: usize,
    ) -> Result<Value> {
        self.budget.charge(at, 1, 480 + 96 * params.len())?;
        let fields = params
            .iter()
            .enumerate()
            .map(|(i, e)| {
                if let E::Named(k, v) = &e.kind {
                    Field::Named(k.clone(), e.at, v.as_ref().clone())
                } else if matches!(e.kind, E::Object(_)) && i + 1 == params.len() {
                    Field::Spread(e.clone())
                } else {
                    Field::Arg(e.clone())
                }
            })
            .collect::<Vec<_>>();
        self.xml_fragment(name, &fields, None, env, at)
    }

    fn xml_fragment(
        &mut self,
        name: &str,
        fields: &[Field],
        body: Option<&Block>,
        env: &Env,
        at: usize,
    ) -> Result<Value> {
        let mut node = Node::new(name, at);
        let values = self.read_fields(fields, env, Some(&mut node.fields), Some(name), false)?;
        Ok(Value::Fragment(Rc::new(Fragment {
            recipe: Default::default(),
            name: name.into(),
            at,
            file: self.file,
            call: (self.file, at),
            content: Content::Primitive(
                Box::new(node),
                values,
                body.map(|b| (b.clone(), env.clone())),
            ),
        })))
    }

    pub(super) fn collect_child(&mut self, value: Value, at: usize, name: &str) -> Result<()> {
        // A statement that produces no result contributes no child, with or
        // without parentheses. Null and other explicit data are retained.
        if matches!(value, Value::Undefined) {
            return Ok(());
        }
        self.submitted_source(&value, at)?;
        let placement = self.current_placement();
        if let Some(p) = &placement {
            let t = self.logical.as_mut().unwrap();
            let n = t.frames.len();
            t.frames[n - 2].children.push(p.clone());
        }
        let items = self.collecting.as_mut().expect("collecting child values");
        self.budget.capacity(items.len() + 1, at, 1)?;
        if let Value::Object(record) = &value {
            let owner: Rc<dyn std::any::Any> = record.clone();
            let trace = self
                .trace
                .scope_ids
                .iter()
                .filter_map(|s| s["id"].as_u64().map(|n| n as usize))
                .collect();
            let trace = vela_stdlib::binding::Submission {
                placement,
                trace,
                site: Some((self.file, at, name.into())),
                calls: self.stack.clone(),
                files: self.call_files.clone(),
            };
            self.observation
                .pending_traces
                .push((items.len(), Rc::downgrade(&owner), trace));
        }
        items.push(value);
        Ok(())
    }

    pub(crate) fn children_argument(
        &mut self,
        body: &Block,
        env: &Env,
        at: usize,
    ) -> Result<Value> {
        let outer = self.collecting.replace(Vec::new());
        let pending = std::mem::take(&mut self.observation.pending_traces);
        let result = self.execute(body, env, true);
        let traces = std::mem::replace(&mut self.observation.pending_traces, pending);
        let values = std::mem::replace(&mut self.collecting, outer).unwrap();
        if !matches!(result?, Flow::Next) {
            return Err(Error::new(
                at,
                "E_CONTROL_FLOW",
                "Control flow cannot escape a child block",
            ));
        }
        let array = Value::array(values);
        self.remember_children(&array);
        if !traces.is_empty() {
            let Value::Array(a) = &array else {
                unreachable!()
            };
            let owner: Rc<dyn std::any::Any> = a.clone();
            let table = &mut self.observation.child_traces;
            if table.len() >= 1024 && table.len().is_power_of_two() {
                table.retain(|_, (a, _)| a.strong_count() > 0);
            }
            table.insert(
                Rc::as_ptr(a) as usize,
                (
                    Rc::downgrade(&owner),
                    traces.into_iter().map(|(i, w, t)| (i, (w, t))).collect(),
                ),
            );
        }
        Ok(array)
    }

    pub(crate) fn call_tag(
        &mut self,
        name: &str,
        fields: &[Field],
        body: Option<&Block>,
        env: &Env,
        at: usize,
    ) -> Result<bool> {
        let collecting = self.collecting.is_some();
        let binding = self.tag_binding(env, name, at)?;
        use crate::ir::TagParams;
        let params = match binding.as_ref() {
            Some(Value::Function(f))
                if !f.is_macro && (f.fragment_factory || !svg::markup_tag(name, fields)) =>
            {
                Some(TagParams::User(&f.params))
            }
            Some(Value::Native(key)) => {
                vela_stdlib::binding::tag(key, collecting).map(TagParams::Library)
            }
            _ => None,
        };
        let value = if let Some(params) = params {
            self.budget
                .charge(at, fields.len(), 64 * params.len() + 96 * fields.len())?;

            if let Some(Value::Function(f)) = &binding {
                if !self.verification.types.is_empty()
                    && !fields.iter().any(|field| matches!(field, Field::Spread(_)))
                {
                    let slots =
                        params.slots(&crate::ir::arguments_only(fields), body.map(|_| at))?;
                    for (i, param) in f.params.iter().enumerate() {
                        if self.verification.types.contains_key(&(f.file, param.at))
                            && matches!(param.kind, E::Id(_))
                            && !slots.contains(&i)
                        {
                            return Err(Error::new(
                                at,
                                "E_FRAGMENT",
                                format!("Missing required parameter {}", param.ident().unwrap()),
                            ));
                        }
                    }
                }
            }
            let (args, sites) = self.tag_arguments(params, fields, body, env, at)?;
            self.call_with(binding.unwrap(), args, Value::Undefined, at, false, &sites)?
        } else {
            match binding {
                Some(v @ Value::Native(_)) if collecting => {
                    if body.is_some()
                        || fields
                            .iter()
                            .any(|f| !self.is_key(f) && !matches!(f, Field::Arg(_)))
                    {
                        return Err(Error::new(
                            at,
                            "E_FRAGMENT",
                            "This native function takes positional arguments",
                        ));
                    }
                    let args = self
                        .read_fields(fields, env, None, None, true)?
                        .into_iter()
                        .map(|(_, v, _)| v)
                        .collect();
                    self.call(v, args, at)?
                }
                Some(_) if name.contains('.') => {
                    return Err(Error::new(
                        at,
                        "E_FRAGMENT",
                        format!("'{name}' cannot be used as an element here"),
                    ));
                }
                None if !svg::native_tag(name)
                    && !svg::markup_tag(name, fields)
                    && !name.contains(':') =>
                {
                    return Err(Error::new(
                        at,
                        "E_NAME",
                        format!("Unknown declarative call {name}"),
                    ))
                }
                _ if collecting => {
                    self.budget.charge(at, 1, 480 + 96 * fields.len())?;
                    self.xml_fragment(name, fields, body, env, at)?
                }
                _ => return Ok(false),
            }
        };
        if collecting {
            self.collect_child(value, at, name)?;
        } else {
            self.emit_fragment(value, at)?;
        }
        Ok(true)
    }

    /// Library bridges can use the same parameter layout and origin table as
    /// a VELA function. Caller expressions are evaluated in source order,
    /// before the child block. Slots are returned in declaration order.
    pub(crate) fn tag_arguments(
        &mut self,
        params: crate::ir::TagParams<'_>,
        fields: &[Field],
        body: Option<&Block>,
        env: &Env,
        at: usize,
    ) -> Result<(Vec<Value>, Vec<(usize, usize)>)> {
        use indexmap::IndexMap;
        // Reject invalid explicit bindings before evaluating any arguments.
        let positional_spread = |field: &Field| {
            matches!(
                field,
                Field::Arg(Expr {
                    kind: E::Spread(_),
                    ..
                })
            )
        };
        let original = fields;
        let args_only = if fields.iter().any(|f| self.is_key(f)) {
            crate::ir::arguments_only(fields)
        } else {
            std::borrow::Cow::Borrowed(fields)
        };
        let fields = args_only.as_ref();
        let mut expanded = fields.iter().any(positional_spread);
        if expanded {
            let fixed: Vec<_> = fields
                .iter()
                .filter(|f| !positional_spread(f))
                .cloned()
                .collect();
            params.slots(&fixed, body.map(|_| at))?;
        } else if fields.iter().any(|f| matches!(f, Field::Spread(_))) {
            params.slots(fields, body.map(|_| at))?;
        } else {
            params.complete_slots(fields, body.map(|_| at))?;
        }
        let mut named = IndexMap::new();
        let mut flat = Vec::new();
        let mut values = Vec::new();
        let mut position = 0;
        for field in original {
            if self.is_key(field) {
                self.place_key(field, env)?;
                continue;
            }
            let index = position;
            position += 1;
            if expanded && matches!(field, Field::Named(..)) {
                let count = flat.len();
                flat.extend_from_slice(&fields[index..]);
                params.complete_slots(&flat, body.map(|_| at))?;
                flat.truncate(count);
                expanded = false;
            }
            let (Field::Arg(expr) | Field::Named(_, _, expr) | Field::Spread(expr)) = field;
            if let E::Spread(inner) = &expr.kind {
                let seq = self.eval(inner, env)?;
                let mut items = Vec::new();
                self.extend_sequence(&mut items, &seq, expr.at)?;
                self.budget
                    .capacity(values.len() + items.len(), expr.at, items.len())?;
                for item in items {
                    flat.push(field.clone());
                    values.push((item, (self.file, expr.at)));
                }
                continue;
            }
            let value = match expr.kind {
                E::Bare(_, n) => {
                    self.budget.charge(expr.at, 1, 0)?;
                    Value::Num(n)
                }
                _ => self.eval(expr, env)?,
            };
            if matches!(value, Value::Object(_)) && !matches!(field, Field::Spread(_)) {
                self.record_argument_sites(expr, &value);
            }
            let site = self.argument_origin(env, expr);
            match field {
                Field::Arg(_) => {
                    flat.push(field.clone());
                    values.push((value, site));
                }
                Field::Named(k, key_at, _) => {
                    if site == (self.file, expr.at) {
                        self.observation.field_keys.insert(site, *key_at);
                    }
                    named.insert(k.clone(), (field.clone(), value, site));
                }
                Field::Spread(_) => {
                    let Value::Object(o) = &value else {
                        return Err(Error::new(
                            expr.at,
                            "E_TYPE",
                            "Attribute spread requires a plain object",
                        ));
                    };
                    let o = o.borrow();
                    self.budget.charge(expr.at, o.len(), 128 * o.len())?;
                    for (k, v) in o.iter() {
                        if k == "children" {
                            return Err(Error::new(
                                expr.at,
                                "E_FRAGMENT",
                                "Cannot spread children",
                            ));
                        }
                        named.insert(
                            k.clone(),
                            (
                                Field::Named(k.clone(), expr.at, expr.clone()),
                                v.clone(),
                                self.attribute_site(&value, k).unwrap_or(site),
                            ),
                        );
                    }
                }
            }
        }
        for (_, (field, v, site)) in named {
            flat.push(field);
            values.push((v, site));
        }
        let slots = params.complete_slots(&flat, body.map(|_| at))?;
        let extra = (params.len() - usize::from(params.attrs())).max(flat.len());
        let mut attrs = IndexMap::new();
        let mut attribute_sites = std::collections::HashMap::new();
        let mut args = vec![
            Value::Undefined;
            slots
                .iter()
                .copied()
                .filter(|&i| i != extra)
                .max()
                .map_or(0, |i| i + 1)
        ];
        let mut sites = vec![(self.file, at); args.len()];
        for ((&slot, (value, site)), field) in slots.iter().zip(values).zip(&flat) {
            if slot == extra {
                let Field::Named(k, ..) = field else {
                    unreachable!()
                };
                attribute_sites.insert(k.clone(), site);
                attrs.insert(k.clone(), value);
            } else {
                args[slot] = value;
                sites[slot] = site;
            }
        }
        if let Some(body) = body {
            args[slots[flat.len()]] = self.children_argument(body, env, at)?;
        }
        if params.attrs() {
            let min = params.len() - 1;
            args.resize(args.len().max(min), Value::Undefined);
            sites.resize(args.len(), (self.file, at));
            let object = Value::object(attrs);
            self.remember_attributes(&object, attribute_sites);
            args.push(object);
            sites.push((self.file, at));
        }
        Ok((args, sites))
    }

    pub(crate) fn emit_fragment(&mut self, value: Value, at: usize) -> Result<()> {
        if matches!(value, Value::Undefined) {
            return Ok(());
        }
        if self.collecting.is_some() {
            return self.collect_child(value, at, "emit!");
        }
        self.submitted_source(&value, at)?;
        let Value::Fragment(fragment) = value else {
            return Err(Error::new(
                at,
                "E_FRAGMENT",
                "emit! requires a fragment value",
            ));
        };
        if self.extension_active() {
            return Err(Error::new(
                at,
                "E_FRAGMENT",
                "Emit fragments in 2D SVG content",
            ));
        }
        if self.stack.len() >= self.budget.limits.depth {
            return Err(self.budget.exceeded(at, "depth", self.stack.len() + 1));
        }
        self.budget.charge(at, 1, 128)?;
        let start = self.document.nodes.len();
        let caller = std::mem::replace(&mut self.file, fragment.file);
        let (file, call) = fragment.call;
        self.call_files.push(file);
        self.stack.push((fragment.name.clone(), call));
        let args = match &fragment.content {
            Content::Body(_, env) => env.arguments(),
            _ => Default::default(),
        };
        let result = self
            .batch(
                args,
                call,
                None,
                Some((&fragment.name, fragment.file, fragment.at)),
                Some((caller, at)),
                |vm| match &fragment.content {
                    Content::Body(block, env) => vm.execute(block, env, true),
                    Content::Library(emit, args) => emit(vm, args, fragment.at),
                    Content::Primitive(template, values, children) => {
                        vm.count_node(fragment.at)?;
                        let (node, ns) = vm.bound_element((**template).clone(), values.clone())?;
                        vm.reserve_head(&node)?;
                        if let Some((body, env)) = children {
                            return vm.children(node, ns, body, env);
                        }
                        vm.finish_node(node)?;
                        Ok(Flow::Next)
                    }
                },
            )
            .and_then(|flow| match flow {
                Flow::Next | Flow::Return(_) => Ok(()),
                _ => Err(Error::new(
                    fragment.at,
                    "E_CONTROL_FLOW",
                    "Control flow cannot cross a fragment boundary",
                )),
            })
            .map_err(|mut e| {
                if e.stack.is_empty() {
                    e.stack.clone_from(&self.stack);
                    e.call_files.clone_from(&self.call_files);
                }
                e.file.get_or_insert(self.file);
                e
            });
        self.file = caller;
        self.stack.pop();
        self.call_files.pop();
        if result.is_ok()
            && self.document.nodes.len() == start + 1
            && self.logical.as_ref().is_some_and(|t| t.frames.len() > 1)
        {
            if let Some(p) = self.current_placement() {
                let root = &self.document.nodes[start];
                if root.series.is_none()
                    && (p.keyed || !root.placement.as_ref().is_some_and(|inner| inner.keyed))
                {
                    self.document.nodes[start].placement = Some(p);
                }
            }
        }
        result
    }
}

impl Fragment {
    pub(crate) fn references(&self, mut env: impl FnMut(&Env)) -> Option<&[Value]> {
        if let Some(recipe) = self.recipe.try_borrow().ok()?.as_ref() {
            env(&recipe.2);
        }
        match &self.content {
            Content::Body(_, e) | Content::Primitive(_, _, Some((_, e))) => env(e),
            Content::Library(_, args) => return Some(args),
            _ => {}
        }
        Some(&[])
    }
}
