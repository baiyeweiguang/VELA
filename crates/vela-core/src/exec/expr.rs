use super::{nullish, Reference};
use crate::builtins::{arithmetic, int32};
use crate::syntax::{Expr, ExprKind as E};
use crate::{Closure, Env, Error, Result, Value, Vm};
use indexmap::IndexMap;
use std::rc::Rc;

fn type_of(v: &Value) -> &'static str {
    match v {
        Value::Undefined => "undefined",
        Value::Num(_) => "number",
        Value::Str(_) | Value::Units(_) => "string",
        Value::Bool(_) => "boolean",
        Value::Function(_) | Value::Wave(_) => "function",
        Value::Native(name) if !matches!(name.as_str(), "Math" | "JSON" | "camera") => "function",
        _ => "object",
    }
}

// Logical operators and the corresponding compound assignments short-circuit
// on the same condition. The decisive operand is returned without coercion.
fn short(op: &str, lhs: &Value) -> bool {
    match op {
        "??" => !nullish(lhs),
        "||" => lhs.truth(),
        "&&" => !lhs.truth(),
        _ => false,
    }
}

impl Vm {
    pub(crate) fn binary(&mut self, op: &str, x: &Value, y: &Value, at: usize) -> Result<Value> {
        if matches!(op, "===" | "!==") {
            return Ok(Value::Bool(x.equal(y) == (op == "===")));
        }
        if matches!(x, Value::Matrix(_)) || matches!(y, Value::Matrix(_)) {
            if op == "*" {
                return self.matrix_product(x, y, at);
            }
            return Err(Error::new(
                at,
                "E_TYPE",
                format!("Matrices do not support operator {op}"),
            ));
        }

        let a = self.primitive(x, at)?;
        let b = self.primitive(y, at)?;
        if op == "+" && (matches!(a, Value::Units(_)) || matches!(b, Value::Units(_))) {
            let mut units = self.coerce_units(&a, at)?;
            units.extend(self.coerce_units(&b, at)?);
            return self.unit_string(units, at);
        }
        if op == "+" && (matches!(a, Value::Str(_)) || matches!(b, Value::Str(_))) {
            let mut text = self.text(&a, at)?;
            text.push_str(&self.text(&b, at)?);
            return self.string(text, at);
        }
        if matches!(op, "<" | ">" | "<=" | ">=") {
            let ordering = if let (Value::Str(a), Value::Str(b)) = (&a, &b) {
                self.charge(at, 1 + (a.chars().count() + b.chars().count()) / 64, 0)?;
                Some(a.encode_utf16().cmp(b.encode_utf16()))
            } else if matches!(a, Value::Str(_) | Value::Units(_))
                && matches!(b, Value::Str(_) | Value::Units(_))
            {
                let (a, b) = (a.units(), b.units());
                self.charge(at, 1 + (a.len() + b.len()) / 64, 0)?;
                Some(a.cmp(&b))
            } else {
                let left = self.numeric(&a, at)?;
                left.partial_cmp(&self.numeric(&b, at)?)
            };
            return Ok(Value::Bool(ordering.is_some_and(|order| match op {
                "<" => order.is_lt(),
                ">" => order.is_gt(),
                "<=" => order.is_le(),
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
            self.eval_inner(node, env, visual)
        })
    }

    fn eval_inner(&mut self, node: &Expr, env: &Env, visual: bool) -> Result<Option<Value>> {
        let at = node.at;
        self.charge(at, 1, 0)?;
        Ok(Some(match &node.kind {
            E::Null => Value::Null,
            E::Bool(x) => Value::Bool(*x),
            E::Num(x) => Value::Num(*x),
            E::Str(s) => self.string(s.clone(), at)?,
            E::Units(s) => self.unit_string(s.clone(), at)?,
            E::Id(name) => {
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
                self.charge(at, 1, 80)?;
                let mut out = Vec::new();
                for item in items {
                    if let E::Spread(value) = &item.kind {
                        let v = self.eval(value, env)?;
                        self.extend_sequence(&mut out, &v, at)?;
                    } else {
                        let v = self.eval(item, env)?;
                        self.capacity(out.len() + 1, at, 1)?;
                        out.push(v);
                    }
                }
                Value::array(out)
            }
            E::Object(items) => {
                self.charge(at, 1, 80)?;
                let mut out = IndexMap::new();
                for (key, item) in items {
                    if let Some(key) = key {
                        let key = self.field_key(key, env)?;
                        let v = self.eval(item, env)?;
                        self.capacity(out.len() + usize::from(!out.contains_key(&key)), at, 1)?;
                        out.insert(key, v);
                    } else {
                        let v = self.eval(item, env)?;
                        self.spread_object(&mut out, &v, at)?;
                    }
                }
                Value::object(out)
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
                self.eval(if cond.truth() { yes } else { no }, env)?
            }
            E::Unary(op, arg) if op == "typeof" => {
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
                if op == "!" {
                    Value::Bool(!v.truth())
                } else {
                    let x = self.numeric(&v, at)?;
                    Value::Num(match op.as_str() {
                        "-" => -x,
                        "~" => (!int32(x)) as f64,
                        _ => x,
                    })
                }
            }
            E::Binary(op, left, right) => {
                let x = self.eval(left, env)?;
                if short(op, &x) {
                    x
                } else if matches!(op.as_str(), "&&" | "||" | "??") {
                    self.eval(right, env)?
                } else {
                    let y = self.eval(right, env)?;
                    self.binary(op, &x, &y, at)?
                }
            }
            E::Assign(op, target, rhs) => {
                if matches!(target.kind, E::ArrayPattern(_) | E::ObjectPattern(_)) {
                    let v = self.eval(rhs, env)?;
                    self.bind(target, v.clone(), env, true, None)?;
                    v
                } else {
                    let reference = self.target(target, env)?;
                    let op = op.trim_end_matches('=');
                    if op.is_empty() {
                        let value = self.eval(rhs, env)?;
                        reference.write(self, value, at)?
                    } else {
                        let x = reference.read(self, at, false)?;
                        if short(op, &x) {
                            x
                        } else {
                            let y = self.eval(rhs, env)?;
                            let value = if matches!(op, "&&" | "||" | "??") {
                                y
                            } else {
                                self.binary(op, &x, &y, at)?
                            };
                            reference.write(self, value, at)?
                        }
                    }
                }
            }
            E::Update(op, target, prefix) => {
                let reference = self.target(target, env)?;
                let v = reference.read(self, at, false)?;
                let old = self.numeric(&v, at)?;
                let value = Value::Num(old + if op == "++" { 1. } else { -1. });
                let new = reference.write(self, value, at)?;
                if *prefix {
                    new
                } else {
                    Value::Num(old)
                }
            }
            E::Lambda(name, params, body) => {
                self.charge(at, 1, 128)?;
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
                }));
                if !name.is_empty() {
                    captured.define(name, f.clone(), false);
                }
                f
            }
            E::Call(callee, params, optional) => {
                let Some((function, receiver)) = self.callee(callee, env, visual)? else {
                    return Ok(None);
                };
                if *optional && nullish(&function) {
                    return Ok(None);
                }
                let args = self.arguments(params, env)?;
                self.call_with(function, args, receiver, at, visual)?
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
            if output.len() > self.limits.string {
                return Err(self.exceeded(at, "string", output.len()));
            }
        }
        self.charge(at, parts.len(), 8 * parts.len())?;
        self.unit_string(output, at)
    }

    fn extend_sequence(&mut self, out: &mut Vec<Value>, value: &Value, at: usize) -> Result<()> {
        match value {
            Value::Array(xs) => {
                let xs = xs.borrow();
                self.capacity(out.len() + xs.len(), at, xs.len())?;
                out.extend(xs.iter().cloned());
            }
            Value::Str(s) => {
                let n = s.chars().count();
                self.capacity(out.len() + n, at, n)?;
                out.extend(s.chars().map(|c| Value::Str(c.to_string())));
            }
            _ => {
                let mut it = self.iterable(value, at)?;
                while let Some(item) = it.next(self, at)? {
                    self.capacity(out.len() + 1, at, 1)?;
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
                self.capacity(out.len() + fields.len(), at, fields.len())?;
                out.extend(fields.iter().map(|(k, v)| (k.clone(), v.clone())));
            }
            Value::Array(_)
            | Value::Str(_)
            | Value::Units(_)
            | Value::Typed(_)
            | Value::Collection(_)
            | Value::Cursor(_) => {
                for (key, v) in self.own_items(value, at)? {
                    self.capacity(out.len() + usize::from(!out.contains_key(&key)), at, 1)?;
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
                    self.capacity(out.len() + 1, arg.at, 1)?;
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
