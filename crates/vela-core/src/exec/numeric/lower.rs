//! Lower a strict subset into a straight-line register plan. Anything not
//! recognized, including an unknown name, uses the ordinary interpreter.
use super::{Op, Plan, Slot};
use crate::{
    builtins,
    syntax::{Body, Expr, ExprKind as E, Stmt, StmtKind as S},
    Closure, Value,
};
use std::{collections::HashMap, rc::Rc};

type Vars = HashMap<String, (Slot, bool)>;

pub(super) fn compile(f: &Rc<Closure>, argc: usize, checks: &crate::verify::State) -> Option<Plan> {
    let mut b = Builder {
        checks,
        ops: vec![],
        depth: 1,
        states: HashMap::new(),
        origins: vec![],
        fuel: 768,
    };
    let args = (0..argc)
        .map(|i| b.emit(Op::Arg(i)))
        .collect::<Option<Vec<_>>>()?;
    let (out, vector) = b.function(f, &args, 1)?;
    // Array.from supplies undefined in the first position for missing
    // entries. map/reduce pass their receiver after the visible arguments.
    // Unused positions need no numeric guard. Defaults always require one
    // because undefined there would execute a separate expression.
    let mut used = vec![false; b.ops.len()];
    for &i in out.iter().chain(b.states.values()) {
        used[i] = true;
    }
    for op in &b.ops {
        match op {
            Op::Neg(i) => used[*i] = true,
            Op::Binary(_, i, j) => {
                used[*i] = true;
                used[*j] = true;
            }
            Op::Noise(i, j) => {
                used[*i] = true;
                if let Some(j) = j {
                    used[*j] = true;
                }
            }
            Op::Read(_, _, indices) | Op::Math(_, indices) => {
                for &i in indices {
                    used[i] = true;
                }
            }
            _ => {}
        }
    }
    for (i, op) in b.ops[..argc].iter_mut().enumerate() {
        if !used[i]
            && !f
                .params
                .get(i)
                .is_some_and(|p| matches!(p.kind, E::Default(..)))
        {
            *op = Op::Num(0.);
        }
    }
    let writes = b.states.into_iter().collect();
    Some(Plan {
        values: Vec::with_capacity(b.ops.len()),
        ops: b.ops,
        origins: b.origins,
        out,
        vector,
        writes,
        depth: b.depth,
        argc,
        cost: None,
    })
}

struct Builder<'a> {
    checks: &'a crate::verify::State,
    ops: Vec<Op>,
    depth: usize,
    states: HashMap<String, Slot>,
    fuel: usize,
    origins: Vec<(usize, usize)>,
}
fn ident(e: &Expr) -> Option<&str> {
    if let E::Id(s) = &e.kind {
        Some(s)
    } else {
        None
    }
}
fn number(e: &Expr) -> Option<f64> {
    if let E::Num(x) = &e.kind {
        Some(*x)
    } else {
        None
    }
}
fn native(receiver: &Expr, vars: &Vars, f: &Closure) -> Option<Value> {
    match &receiver.kind {
        E::Id(name) if !vars.contains_key(name) => f.env.immutable(name),
        E::Get(base, key, false) => {
            let E::Str(k) = &key.kind else { return None };
            let name = ident(base)?;
            if vars.contains_key(name)
                || !matches!(f.env.immutable(name), Some(Value::Native(n)) if n=="Math")
            {
                return None;
            }
            if let Some(x) = builtins::constant(k) {
                return Some(Value::Num(x));
            }
            builtins::MATH
                .contains(&k.as_str())
                .then(|| Value::Native(k.clone()))
        }
        _ => None,
    }
}

impl Builder<'_> {
    // Never optimize through an unchecked parameter, return or local write.
    fn annotated(&self, f: &Closure, at: usize) -> bool {
        self.checks.guarded && self.checks.types.contains_key(&(f.file, at))
    }
    fn emit(&mut self, op: Op) -> Option<Slot> {
        if self.ops.len() >= 256 {
            return None;
        }
        let i = self.ops.len();
        self.ops.push(op);
        Some(i)
    }
    fn binary(&mut self, op: &str, x: Slot, y: Slot) -> Option<Slot> {
        if !matches!(
            op,
            "+" | "-" | "*" | "/" | "%" | "**" | "&" | "|" | "^" | "<<" | ">>" | ">>>"
        ) {
            return None;
        }
        self.emit(Op::Binary(op.into(), x, y))
    }
    fn function(
        &mut self,
        f: &Rc<Closure>,
        args: &[Slot],
        depth: usize,
    ) -> Option<(Vec<Slot>, bool)> {
        if self.annotated(f, f.at) || depth > 4 || f.is_macro || f.params.len() > 16 {
            return None;
        }
        self.depth = self.depth.max(depth);
        self.origins.push((f.file, f.at));
        let mut vars = Vars::new();
        for (i, param) in f.params.iter().enumerate() {
            if self.annotated(f, param.at) {
                return None;
            }
            let (name, s) = match &param.kind {
                E::Id(name) => (name.as_str(), *args.get(i)?),
                E::Default(target, v) => {
                    let x = match args.get(i) {
                        Some(s) => *s,
                        None => self.emit(Op::Num(number(v)?))?,
                    };
                    (ident(target)?, x)
                }
                _ => return None,
            };
            if vars.insert(name.to_string(), (s, true)).is_some() {
                return None;
            }
        }
        let expr = match &f.body {
            Body::Expr(expr) => expr.as_ref(),
            Body::Block(block) => {
                let (last, code) = block.code.split_last()?;
                let S::Return(Some(expr)) = &last.kind else {
                    return None;
                };
                self.statements(code, &mut vars, f, depth)?;
                expr
            }
        };
        if let E::Array(items) = &expr.kind {
            if depth != 1 || items.len() > 16 {
                return None;
            }
            let out = items
                .iter()
                .map(|e| self.expr(e, &vars, f, depth))
                .collect::<Option<Vec<_>>>()?;
            Some((out, true))
        } else {
            Some((vec![self.expr(expr, &vars, f, depth)?], false))
        }
    }
    fn statements(
        &mut self,
        code: &[Stmt],
        vars: &mut Vars,
        f: &Rc<Closure>,
        depth: usize,
    ) -> Option<()> {
        for stmt in code {
            self.fuel = self.fuel.checked_sub(1)?;
            match &stmt.kind {
                S::Declare { mutable, bindings } => {
                    for (target, init) in bindings {
                        if self.annotated(f, target.at) {
                            return None;
                        }
                        let name = ident(target)?;
                        let s = self.expr(init.as_ref()?, vars, f, depth)?;
                        if vars.insert(name.into(), (s, *mutable)).is_some() {
                            return None;
                        }
                    }
                }
                S::Expr(expr) => {
                    let E::Assign(op, target, rhs) = &expr.kind else {
                        return None;
                    };
                    let name = ident(target)?;
                    let right = self.expr(rhs, vars, f, depth)?;
                    let assign = |b: &mut Self, left| {
                        if op == "=" {
                            Some(right)
                        } else {
                            b.binary(op.trim_end_matches('='), left, right)
                        }
                    };
                    if let Some((slot, mutable)) = vars.get_mut(name) {
                        if !*mutable {
                            return None;
                        }
                        *slot = assign(self, *slot)?;
                    } else {
                        // A helper could alias a state cell through another
                        // name. Keep all transitive writes on the slow path.
                        if self.checks.guarded
                            || depth != 1
                            || self.origins.len() > 1
                            || !f.env.lookup(name)?.2
                        {
                            return None;
                        }
                        let left = self.read(name, vars, f, depth)?;
                        let s = assign(self, left)?;
                        self.states.insert(name.into(), s);
                    }
                }
                S::Loop {
                    kind,
                    init,
                    cond,
                    update,
                    body,
                } if kind == "for" => {
                    let S::Declare {
                        mutable: true,
                        bindings,
                    } = &init.as_ref()?.kind
                    else {
                        return None;
                    };
                    let [(target, Some(start))] = bindings.as_slice() else {
                        return None;
                    };
                    let (name, first) = (ident(target)?, number(start)?);
                    let E::Binary(op, test, bound) = &cond.as_ref()?.kind else {
                        return None;
                    };
                    let end = number(bound)?;
                    let [Expr {
                        kind: E::Update(inc, counter, _),
                        ..
                    }] = update.as_slice()
                    else {
                        return None;
                    };
                    if self.annotated(f, target.at)
                        || inc != "++"
                        || ident(counter)? != name
                        || op != "<"
                        || ident(test)? != name
                        || vars.contains_key(name)
                        || first.fract() != 0.
                        || end.fract() != 0.
                        || first.abs() > 1e6
                        || !(1.0..=16.).contains(&(end - first))
                        || body.code.iter().any(|s| !matches!(s.kind, S::Expr(_)))
                    {
                        return None;
                    }
                    for i in 0..(end - first) as usize {
                        let slot = self.emit(Op::Num(first + i as f64))?;
                        vars.insert(name.into(), (slot, false));
                        self.statements(&body.code, vars, f, depth)?;
                    }
                    vars.remove(name);
                }
                _ => return None,
            }
        }
        Some(())
    }
    fn read(&mut self, name: &str, vars: &Vars, f: &Rc<Closure>, depth: usize) -> Option<Slot> {
        if let Some((slot, _)) = vars.get(name) {
            return Some(*slot);
        }
        if depth == 1 {
            if let Some(slot) = self.states.get(name) {
                return Some(*slot);
            }
        }
        match f.env.immutable(name) {
            Some(Value::Num(n)) => self.emit(Op::Num(n)),
            _ => self.emit(Op::Read(Rc::downgrade(f), name.to_string(), vec![])),
        }
    }
    fn expr(&mut self, e: &Expr, vars: &Vars, f: &Rc<Closure>, depth: usize) -> Option<Slot> {
        self.fuel = self.fuel.checked_sub(1)?;
        match &e.kind {
            E::Num(n) => self.emit(Op::Num(*n)),
            E::Id(name) => self.read(name, vars, f, depth),
            E::Group(v) => self.expr(v, vars, f, depth),
            E::Unary(op, v) => {
                let x = self.expr(v, vars, f, depth)?;
                match op.as_str() {
                    "-" => self.emit(Op::Neg(x)),
                    "+" => Some(x),
                    _ => None,
                }
            }
            E::Binary(op, l, r) => {
                let a = self.expr(l, vars, f, depth)?;
                let b = self.expr(r, vars, f, depth)?;
                self.binary(op, a, b)
            }
            E::Get(..) => {
                if let Some(Value::Num(x)) = native(e, vars, f) {
                    return self.emit(Op::Num(x));
                }
                let mut indices = vec![];
                let mut cur = e;
                while let E::Get(base, key, false) = &cur.kind {
                    indices.push(self.expr(key, vars, f, depth)?);
                    cur = base;
                }
                let name = ident(cur)?;
                if vars.contains_key(name) || self.states.contains_key(name) {
                    return None;
                }
                indices.reverse();
                self.emit(Op::Read(Rc::downgrade(f), name.into(), indices))
            }
            E::Call(callee, args, false) if args.len() <= 8 => {
                let fun = native(callee, vars, f)?;
                let xs = args
                    .iter()
                    .map(|arg| self.expr(arg, vars, f, depth))
                    .collect::<Option<Vec<_>>>()?;
                self.depth = self.depth.max(depth + 1);
                match fun {
                    Value::Native(n) if builtins::MATH.contains(&n.as_str()) => {
                        self.emit(Op::Math(n, xs))
                    }
                    Value::Native(n) if n == "noise" && (1..=2).contains(&xs.len()) => {
                        self.emit(Op::Noise(xs[0], xs.get(1).copied()))
                    }
                    Value::Function(helper) if self.states.is_empty() => {
                        let (out, _) = self.function(&helper, &xs, depth + 1)?;
                        Some(out[0])
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }
}
