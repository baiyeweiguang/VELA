use super::{nullish, Reference};
use crate::builtins::{arithmetic, int32};
use crate::ir::{Expr, ExprKind as E, Op};
use crate::{Closure, Env, Error, Execution, Result, Value};
use indexmap::IndexMap;
use std::rc::Rc;

fn type_of(v: &Value) -> &'static str {
    match v {
        Value::Undefined => "undefined",
        Value::Identity(_) => "identity",
        Value::Num(_) => "number",
        Value::Str(_) | Value::Units(_) => "string",
        Value::Bool(_) => "boolean",
        Value::Function(_) => "function",
        _ if v.library_name().is_some() => "function",
        Value::Native(name)
            if !matches!(name.as_str(), "Math" | "JSON" | vela_stdlib::binding::INPUT) =>
        {
            "function"
        }
        _ => "object",
    }
}

impl Execution {
    // Both logical operators and their compound assignments return the
    // selected operand unchanged. Evaluate the RHS only if it is needed.
    // None also prevents a compound assignment from invoking a setter.
    fn binary_rhs(
        &mut self,
        op: Op,
        lhs: &Value,
        rhs: &Expr,
        env: &Env,
        at: usize,
    ) -> Result<Option<Value>> {
        match op {
            Op::Coalesce if !nullish(lhs) => Ok(None),
            Op::Or if lhs.truth() => Ok(None),
            Op::And if !lhs.truth() => Ok(None),
            Op::And | Op::Or | Op::Coalesce => self.choice(at, 0, |vm| vm.eval(rhs, env)).map(Some),
            _ => {
                let value = self.eval(rhs, env)?;
                self.binary(op, lhs, &value, at).map(Some)
            }
        }
    }

    fn binary(&mut self, op: Op, x: &Value, y: &Value, at: usize) -> Result<Value> {
        if op == Op::IdentityEq
            && !matches!(x, Value::Identity(_))
            && !matches!(y, Value::Identity(_))
        {
            return Err(Error::new(
                at,
                "E_UNSUPPORTED",
                "Use === for ordinary values. == compares identities",
            ));
        }
        if op == Op::IdentityEq
            || matches!(x, Value::Identity(_))
            || matches!(y, Value::Identity(_))
        {
            if let (Value::Identity(a), Value::Identity(b)) = (x, y) {
                if matches!(op, Op::IdentityEq | Op::Eq | Op::Ne) {
                    return Ok(Value::Bool((a == b) != (op == Op::Ne)));
                }
            }
            return Err(Error::new(
                at,
                "E_TYPE",
                "identity comparison requires two identities",
            ));
        }
        if matches!(op, Op::Eq | Op::Ne) {
            return Ok(Value::Bool(x.equal(y) == (op == Op::Eq)));
        }
        if matches!(x, Value::Matrix(_)) || matches!(y, Value::Matrix(_)) {
            if op == Op::Mul {
                return self.matrix_product(x, y, at);
            }
            return Err(Error::new(
                at,
                "E_TYPE",
                format!("Matrices do not support operator {op}"),
            ));
        }

        // Plain numbers need neither primitive conversion nor temporary values.
        let comparison = matches!(op, Op::Lt | Op::Gt | Op::Le | Op::Ge);
        if let (Value::Num(a), Value::Num(b)) = (x, y) {
            if !comparison {
                return Ok(Value::Num(arithmetic(op, *a, *b)));
            }
        }
        let a = self.primitive(x, at)?;
        let b = self.primitive(y, at)?;
        if op == Op::Add && (matches!(a, Value::Units(_)) || matches!(b, Value::Units(_))) {
            let mut units = self.coerce_units(&a, at)?;
            units.extend(self.coerce_units(&b, at)?);
            return self.unit_string(units, at);
        }
        if op == Op::Add && (matches!(a, Value::Str(_)) || matches!(b, Value::Str(_))) {
            let mut text = self.text(&a, at)?;
            text.push_str(&self.text(&b, at)?);
            return self.string(text, at);
        }
        if comparison {
            let ordering = if let (Value::Str(a), Value::Str(b)) = (&a, &b) {
                self.budget
                    .charge(at, 1 + (a.chars().count() + b.chars().count()) / 64, 0)?;
                Some(a.encode_utf16().cmp(b.encode_utf16()))
            } else if matches!(a, Value::Str(_) | Value::Units(_))
                && matches!(b, Value::Str(_) | Value::Units(_))
            {
                let (a, b) = (a.units(), b.units());
                self.budget.charge(at, 1 + (a.len() + b.len()) / 64, 0)?;
                Some(a.cmp(&b))
            } else {
                let left = self.numeric(&a, at)?;
                left.partial_cmp(&self.numeric(&b, at)?)
            };
            return Ok(Value::Bool(ordering.is_some_and(|order| match op {
                Op::Lt => order.is_lt(),
                Op::Gt => order.is_gt(),
                Op::Le => order.is_le(),
                _ => order.is_ge(),
            })));
        }
        Ok(Value::Num(arithmetic(
            op,
            self.numeric(&a, at)?,
            self.numeric(&b, at)?,
        )))
    }

    pub(crate) fn eval(&mut self, node: &Expr, env: &Env) -> Result<Value> {
        self.eval_stmt_expr(node, env, false)
    }

    pub(super) fn eval_stmt_expr(&mut self, node: &Expr, env: &Env, visual: bool) -> Result<Value> {
        Ok(self.eval_chain(node, env, visual)?.unwrap_or_default())
    }

    // Only Get and Call propagate a short circuit through their immediate
    // receiver. Parentheses, argument lists and operators end that chain.
    pub(super) fn eval_chain(
        &mut self,
        node: &Expr,
        env: &Env,
        visual: bool,
    ) -> Result<Option<Value>> {
        stacker::maybe_grow(128 * 1024, 2 * 1024 * 1024, || {
            let mut result = self.eval_inner(node, env, visual)?;
            if self.binding.facts.inspection
                && !self.observation.inspecting
                && matches!(&node.kind, E::Call(callee,..) if self.binding.deps(self.file,node.at).dynamic()
                    || callee.ident().is_some_and(|name|env.recipe(name).is_some()))
            {
                if let Some(Value::Fragment(f)) = &mut result {
                    if Rc::strong_count(f) == 1 {
                        self.budget.charge(node.at, 0, 128)?;
                        // Weak allocation records must not prevent an outer wrapper
                        // from replacing the inner observation recipe.
                        *f.recipe.borrow_mut() =
                            Some(Box::new((self.file, node.clone(), env.clone())));
                    }
                }
            }
            if self.logical.is_some() {
                if let Some(v) = &result {
                    self.observe_object(v, node.at)?;
                }
            }
            Ok(result)
        })
    }

    fn eval_inner(&mut self, node: &Expr, env: &Env, visual: bool) -> Result<Option<Value>> {
        let at = node.at;
        self.budget.charge(at, 1, 0)?;
        Ok(Some(match &node.kind {
            E::Null => Value::Null,
            E::Bool(x) => Value::Bool(*x),
            E::Num(x) => Value::Num(*x),
            E::Str(s) | E::Bare(s, _) => self.string(s.to_string(), at)?,
            E::Units(s) => self.unit_string(s.clone(), at)?,
            E::Assign(..) | E::Update(..) if self.observation.inspecting => {
                return Err(Error::new(
                    at,
                    "E_READONLY",
                    "Writes are disabled during inspection",
                ))
            }
            E::Id(name)
                if self.observation.inspecting && name == "time" && env.input_binding(name) =>
            {
                Value::Num(self.observation.inspect_time.ok_or_else(|| {
                    Error::new(at, "E_INPUT", "Dynamic inspection requires options.time")
                })?)
            }
            E::Id(name)
                if self.observation.inspecting && name == "viewport" && env.input_binding(name) =>
            {
                self.observation.inspect_viewport.clone().ok_or_else(|| {
                    Error::new(at, "E_INPUT", "Inspection requires options.viewport")
                })?
            }
            E::Id(name) => {
                if self.observation.inspecting {
                    if env.written(name) || self.was_modified(env.get(name, at)?, at)? {
                        return Err(Error::new(
                            at,
                            "E_READONLY",
                            "Cannot resample a modified capture",
                        ));
                    }
                    if let Some((owner, recipe)) = env.recipe(name) {
                        let key = Rc::as_ptr(&recipe) as usize;
                        if let Some(value) = self.observation.samples.get(&key) {
                            return value.get(name, at).map(Some);
                        }
                        let file = std::mem::replace(&mut self.file, recipe.0);
                        let scope = Env::new(Some(owner.clone()));
                        let result = (|| {
                            let value = self.eval(&recipe.1, &owner)?;
                            for n in super::value::pattern_names(&recipe.2) {
                                scope.define(n, Value::Unset, false);
                            }
                            self.init(&recipe.2, value, &scope)?;
                            scope.get(name, at)
                        })();
                        self.file = file;
                        self.observation.samples.insert(key, scope);
                        return result.map(Some);
                    }
                }
                let v = env.get(name, at)?;
                if matches!(&v, Value::Function(f) if f.is_macro) {
                    return Err(Error::new(
                        at,
                        "E_MACRO_CONTEXT",
                        "Macros can only be called as statements inside visual blocks",
                    ));
                }
                v
            }
            E::Get(..) => {
                let Some(reference) = self.reference(node, env)? else {
                    return Ok(None);
                };
                reference.read(self, at, false)?
            }
            E::Group(inner) => self.eval(inner, env)?,
            E::Chain(inner) => self.eval_stmt_expr(inner, env, visual)?,
            E::Template(parts) => self.template(parts, env, at)?,
            E::Array(items) => {
                self.budget.charge(at, 1, 80)?;
                let mut out = Vec::new();
                for item in items {
                    if let E::Spread(value) = &item.kind {
                        let v = self.eval(value, env)?;
                        self.extend_sequence(&mut out, &v, at)?;
                    } else {
                        let v = self.eval(item, env)?;
                        self.budget.capacity(out.len() + 1, at, 1)?;
                        out.push(v);
                    }
                }
                Value::array(out)
            }
            E::Object(items) => {
                self.budget.charge(at, 1, 80)?;
                let mut out = IndexMap::new();
                let mut sites = std::collections::HashMap::new();
                for (key, item) in items {
                    if let Some(key) = key {
                        let key = self.field_key(key, env)?;
                        let v = self.eval(item, env)?;
                        self.budget.capacity(
                            out.len() + usize::from(!out.contains_key(&key)),
                            at,
                            1,
                        )?;
                        sites.remove(&key);
                        if let Some(site) = item.ident().and_then(|name| env.origin(name)) {
                            sites.insert(key.clone(), site);
                        }
                        out.insert(key, v);
                    } else {
                        let v = self.eval(item, env)?;
                        self.spread_object(&mut out, &v, at)?;
                        if let Value::Object(o) = &v {
                            for key in o.borrow().keys() {
                                sites.remove(key);
                                if let Some(site) = self.attribute_site(&v, key) {
                                    sites.insert(key.clone(), site);
                                }
                            }
                        } else {
                            sites.clear();
                        }
                    }
                }
                let value = Value::object(out);
                self.remember_attributes(&value, sites);
                value
            }
            E::New(name, params) => {
                if !matches!(env.get(name,at)?,Value::Native(id) if id==*name) {
                    return Err(Error::new(
                        at,
                        "E_UNSUPPORTED",
                        "new supports only built-in constructors",
                    ));
                }
                let args = self.arguments(params, env)?;
                self.construct(name, args, at)?
            }
            E::Choose(test, yes, no) => {
                let cond = self.eval(test, env)?;
                self.choice(test.at, cond.truth() as u64, |vm| {
                    vm.eval(if cond.truth() { yes } else { no }, env)
                })?
            }
            E::Unary(Op::Typeof, arg) => {
                let mut inner = arg.as_ref();
                while let E::Group(next) = &inner.kind {
                    inner = next;
                }
                let ty = if let E::Id(name) = &inner.kind {
                    if !env.has(name) {
                        "undefined"
                    } else {
                        let r = Reference::Name(env.clone(), name.clone());
                        type_of(&r.read(self, inner.at, false)?)
                    }
                } else {
                    type_of(&self.eval(inner, env)?)
                };
                Value::Str(ty.into())
            }
            E::Unary(op, arg) => {
                let v = self.eval(arg, env)?;
                if *op == Op::BitAnd {
                    self.identity_of(&v, at)?
                } else if matches!(v, Value::Identity(_)) {
                    return Err(Error::new(at, "E_TYPE", "invalid identity operator"));
                } else if *op == Op::Not {
                    Value::Bool(!v.truth())
                } else {
                    let x = self.numeric(&v, at)?;
                    Value::Num(match op {
                        Op::Sub => -x,
                        Op::BitNot => (!int32(x)) as f64,
                        _ => x,
                    })
                }
            }
            E::Binary(op, left, right) => {
                if let Some(value) = self.numeric_expression(node, env) {
                    return Ok(Some(value));
                }
                let x = self.eval(left, env)?;
                self.binary_rhs(*op, &x, right, env, at)?.unwrap_or(x)
            }
            E::Assign(op, target, rhs) => {
                if matches!(target.kind, E::ArrayPattern(_) | E::ObjectPattern(_)) {
                    let v = self.eval(rhs, env)?;
                    self.bind(target, v.clone(), env, true, None)?;
                    v
                } else {
                    let reference = self.target(target, env)?;
                    if let Some(operator) = op.compound() {
                        let x = reference.read(self, at, false)?;
                        match self.binary_rhs(operator, &x, rhs, env, at)? {
                            Some(value) => reference.write(self, value, at)?,
                            None => x,
                        }
                    } else {
                        let value = self.eval(rhs, env)?;
                        reference.write(self, value, at)?
                    }
                }
            }
            E::Update(op, target, prefix) => {
                let reference = self.target(target, env)?;
                let v = reference.read(self, at, false)?;
                let old = self.numeric(&v, at)?;
                let value = Value::Num(old + if *op == Op::Inc { 1. } else { -1. });
                let new = reference.write(self, value, at)?;
                if *prefix {
                    new
                } else {
                    Value::Num(old)
                }
            }
            E::Fragment(body) => self.fragment(body, env, at)?,
            E::Lambda(name, params, body) => {
                self.budget.charge(at, 1, 128)?;
                let captured = if name.is_empty() {
                    env.clone()
                } else {
                    Env::new(Some(env.clone()))
                };
                let f = Value::Function(Rc::new(Closure {
                    name: name.clone(),
                    params: params.clone(),
                    body: body.clone(),
                    env: captured.clone(),
                    at,
                    file: self.file,
                    is_macro: false,
                    external: None,
                    fragment_factory: match body {
                        crate::ir::Body::Block(b) => b.fragment_factory(),
                        crate::ir::Body::Expr(e) => matches!(e.kind, E::Fragment(_)),
                    },
                }));
                if !name.is_empty() {
                    captured.define(name, f.clone(), false);
                }
                f
            }
            E::Call(callee, params, optional) => {
                if let E::Id(name) = &callee.kind {
                    if crate::svg::native_tag(name) && !env.has(name) {
                        return self
                            .primitive_fragment(name, params, env, callee.at)
                            .map(Some);
                    }
                }
                let Some((function, receiver)) = self.callee(callee, env, visual)? else {
                    return Ok(None);
                };
                if *optional && nullish(&function) {
                    return Ok(None);
                }
                if params.iter().any(|e| matches!(e.kind, E::Named(..)))
                    || matches!(&function,Value::Function(f) if matches!(f.params.last().map(|p|&p.kind),Some(E::Attrs(_))))
                {
                    use crate::ir::TagParams;
                    let signature = match &function {
                        Value::Function(f) => Some(TagParams::User(&f.params)),
                        Value::Native(k) => {
                            vela_stdlib::binding::tag(k, true).map(TagParams::Library)
                        }
                        _ => None,
                    }
                    .ok_or_else(|| Error::new(at, "E_SIGNATURE", "Call has no named parameters"))?;
                    let fields = crate::ir::call_fields(params);
                    let (args, sites) = self.tag_arguments(signature, &fields, None, env, at)?;
                    return self
                        .call_with(function, args, receiver, at, visual, &sites)
                        .map(Some);
                }
                let args = self.arguments(params, env)?;
                let sites = if matches!(&function, Value::Function(f) if f.fragment_factory) {
                    self.budget.charge(at, 0, params.len() * 16)?;
                    params
                        .iter()
                        .take_while(|p| !matches!(p.kind, E::Spread(_)))
                        .map(|p| self.argument_origin(env, p))
                        .collect::<Vec<_>>()
                } else {
                    vec![]
                };
                self.call_with(function, args, receiver, at, visual, &sites)?
            }
            _ => return Err(Error::new(at, "E_PARSE", "Expected an expression")),
        }))
    }

    fn coerce_units(&mut self, value: &Value, at: usize) -> Result<Vec<u16>> {
        if let Value::Units(seq) = value {
            return Ok(seq.as_ref().clone());
        }
        Ok(self.text(value, at)?.encode_utf16().collect())
    }

    fn template(&mut self, parts: &[Expr], env: &Env, at: usize) -> Result<Value> {
        // Literal fragments alternate with evaluated expressions. Keep lone
        // surrogate halves intact until all interpolations are joined.
        let mut output = Vec::new();
        for (i, item) in parts.iter().enumerate() {
            match (i % 2, &item.kind) {
                (0, E::Str(s)) => output.extend(s.encode_utf16()),
                (0, E::Units(s)) => output.extend(s),
                _ => {
                    let value = self.eval(item, env)?;
                    output.extend(self.coerce_units(&value, at)?);
                }
            }
            if output.len() > self.budget.limits.string {
                return Err(self.budget.exceeded(at, "string", output.len()));
            }
        }
        self.budget.charge(at, parts.len(), 8 * parts.len())?;
        self.unit_string(output, at)
    }

    pub(super) fn extend_sequence(
        &mut self,
        out: &mut Vec<Value>,
        value: &Value,
        at: usize,
    ) -> Result<()> {
        match value {
            Value::Array(xs) => {
                let xs = xs.borrow();
                self.budget.capacity(out.len() + xs.len(), at, xs.len())?;
                out.extend(xs.iter().cloned());
            }
            Value::Str(s) => {
                let n = s.chars().count();
                self.budget.capacity(out.len() + n, at, n)?;
                out.extend(s.chars().map(|c| Value::Str(c.to_string())));
            }
            _ => {
                let mut it = self.iterable(value, at)?;
                while let Some(item) = it.next(self, at)? {
                    self.budget.capacity(out.len() + 1, at, 1)?;
                    out.push(item);
                }
            }
        }
        Ok(())
    }

    fn spread_object(
        &mut self,
        out: &mut IndexMap<String, Value>,
        value: &Value,
        at: usize,
    ) -> Result<()> {
        match value {
            Value::Undefined | Value::Null | Value::Bool(_) | Value::Num(_) => {}
            Value::Object(fields) => {
                let fields = fields.borrow();
                self.budget
                    .capacity(out.len() + fields.len(), at, fields.len())?;
                out.extend(fields.iter().map(|(k, v)| (k.clone(), v.clone())));
            }
            Value::Array(_)
            | Value::Str(_)
            | Value::Units(_)
            | Value::Typed(_)
            | Value::Collection(_)
            | Value::Cursor(_) => {
                for (key, v) in self.own_items(value, at)? {
                    self.budget.capacity(
                        out.len() + usize::from(!out.contains_key(&key)),
                        at,
                        1,
                    )?;
                    out.insert(key, v);
                }
            }
            _ => return Err(Error::new(at, "E_TYPE", "Object spread requires data")),
        }
        Ok(())
    }

    fn arguments(&mut self, params: &[Expr], env: &Env) -> Result<Vec<Value>> {
        // Spread expansion copies arguments as it goes. Later args may mutate
        // earlier source arrays, but must not change this expanded call.
        let spread = params.iter().any(|p| matches!(p.kind, E::Spread(_)));
        let mut out = Vec::with_capacity(params.len());
        for arg in params {
            if let E::Spread(item) = &arg.kind {
                let value = self.eval(item, env)?;
                self.extend_sequence(&mut out, &value, arg.at)?;
            } else {
                if spread {
                    self.budget.capacity(out.len() + 1, arg.at, 1)?;
                }
                out.push(self.eval(arg, env)?);
            }
        }
        Ok(out)
    }

    fn callee(&mut self, expr: &Expr, env: &Env, visual: bool) -> Result<Option<(Value, Value)>> {
        let mut node = expr;
        while let E::Group(inner) = &node.kind {
            node = inner;
        }
        match &node.kind {
            // Parenthesized member references preserve their receiver. A
            // short circuit inside parentheses becomes a plain undefined.
            E::Chain(inner) => Ok(Some(self.callee(inner, env, visual)?.unwrap_or_default())),
            E::Id(_) if self.observation.inspecting => {
                Ok(Some((self.eval(node, env)?, Value::Undefined)))
            }
            E::Id(_) | E::Get(..) => {
                let Some(reference) = self.reference(node, env)? else {
                    return Ok(None);
                };
                let function = reference.read(self, node.at, visual)?;
                let receiver = match reference {
                    Reference::Property(value, _) => value,
                    _ => Value::Undefined,
                };
                Ok(Some((function, receiver)))
            }
            _ => Ok(self
                .eval_chain(node, env, false)?
                .map(|v| (v, Value::Undefined))),
        }
    }
}
