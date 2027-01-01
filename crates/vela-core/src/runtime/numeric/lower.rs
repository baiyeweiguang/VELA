//! Lower a strict subset into a straight-line register plan. Anything not
//! recognized, including an unknown name, uses the ordinary interpreter.
use super::{Op, Plan, Slot};
use crate::{
    builtins,
    ir::{BodyRef, Expr, ExprKind as E, Op as Operator, Stmt, StmtKind as S},
    Closure, Env, Value,
};
use std::{collections::HashMap, rc::Rc};

mod branches;
#[cfg(test)]
mod tests;

type Vars = HashMap<String, (Slot, bool)>;

/// A subtree inside a dynamic statement has no stable closure or lexical
/// frame. Reuse the same total, allocation-free subset as a select arm.
/// Each visited node (including grouping and unary plus) costs one VM step.
pub(super) fn expression(expr: &Expr, checks: &crate::verify::State) -> Option<super::Expression> {
    let mut b = Builder::new(checks);
    b.speculative = true;
    let start = super::map::REGISTERS;
    b.fuel = start;
    let out = stacker::maybe_grow(512 << 10, 2 << 20, || {
        b.expr(expr, &Vars::new(), Scope::Expression, 1)
    })?;
    let mut names = vec![String::new(); b.states.len()];
    for (name, slot) in b.states {
        let Op::Arg(i) = b.ops[slot] else { return None };
        names[i] = name;
    }
    Some(super::Expression {
        tape: super::map::Tape::lower(&b.ops, names.len(), &[out])?,
        names,
        steps: start - b.fuel,
    })
}

pub(super) fn compile(f: &Rc<Closure>, argc: usize, checks: &crate::verify::State) -> Option<Plan> {
    let mut b = Builder::new(checks);
    let args = (0..argc)
        .map(|i| b.emit(Op::Arg(i)))
        .collect::<Option<Vec<_>>>()?;
    let (out, vector) = stacker::maybe_grow(512 << 10, 2 << 20, || b.function(f, &args, 1))?;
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
            Op::Select(test, yes, no) => {
                used[*test] = true;
                used[*yes] = true;
                used[*no] = true;
            }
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
        dispatch: Default::default(),
        tape: None,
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

/// The lowering pass borrows lexical facts. A static loop never constructs
/// a fake environment or materializes runtime closures to resolve helpers.
pub(in crate::runtime) trait Lexical {
    fn writable(&self, name: &str) -> bool;
    fn helper(&self, name: &str) -> Option<(&[Expr], BodyRef<'_>)>;
}

#[derive(Clone, Copy)]
pub(super) enum Scope<'a> {
    Closure(&'a Rc<Closure>),
    Loop(&'a Env, usize),
    Program(&'a dyn Lexical),
    Expression,
}

impl Scope<'_> {
    fn immutable(self, name: &str) -> Option<Value> {
        match self {
            Self::Closure(f) => f.env.immutable(name),
            Self::Loop(env, _) => env.immutable(name),
            Self::Program(_) => (name == "Math").then(|| Value::Native("Math".into())),
            Self::Expression => None,
        }
    }
    fn writable(self, name: &str) -> bool {
        match self {
            Self::Closure(f) => f.env.lookup(name).is_some_and(|v| v.2),
            Self::Loop(env, _) => env.lookup(name).is_some_and(|v| v.2),
            Self::Program(symbols) => symbols.writable(name),
            Self::Expression => false,
        }
    }
    fn owner(self) -> std::rc::Weak<Closure> {
        match self {
            Self::Closure(f) => Rc::downgrade(f),
            _ => Default::default(),
        }
    }
}

/// The body shares the closure lowerer's lexical resolution and ordered
/// assignment rules. Reserve slot zero for the read-only induction variable.
pub(super) fn loop_body(
    checks: &crate::verify::State,
    scope: Scope<'_>,
    body: &[Stmt],
    counter: &str,
    first: f64,
    inline: bool,
) -> Option<(Vec<Op>, HashMap<String, Slot>)> {
    let mut b = Builder::new(checks);
    b.inline_loop = inline;
    let mut vars = Vars::from([(counter.to_owned(), (b.emit(Op::Num(first))?, false))]);
    stacker::maybe_grow(512 << 10, 2 << 20, || {
        b.statements(body, &mut vars, scope, 1)
    })?;
    Some((b.ops, b.states))
}

struct Builder<'a> {
    checks: &'a crate::verify::State,
    ops: Vec<Op>,
    depth: usize,
    states: HashMap<String, Slot>,
    fuel: usize,
    inline_loop: bool,
    speculative: bool,
    origins: Vec<(usize, usize)>,
}
fn number(e: &Expr) -> Option<f64> {
    if let E::Num(x) = &e.kind {
        Some(*x)
    } else {
        None
    }
}
fn native(receiver: &Expr, vars: &Vars, f: Scope<'_>) -> Option<Value> {
    match &receiver.kind {
        E::Id(name) if !vars.contains_key(name) => f.immutable(name),
        E::Get(base, key, false) => {
            let E::Str(k) = &key.kind else { return None };
            let name = base.ident()?;
            if vars.contains_key(name)
                || !matches!(f.immutable(name), Some(Value::Native(n)) if n=="Math")
            {
                return None;
            }
            if let Some(x) = builtins::constant(k) {
                return Some(Value::Num(x));
            }
            super::MathFn::resolve(k).map(|_| Value::Native(k.to_string()))
        }
        _ => None,
    }
}

impl<'a> Builder<'a> {
    fn new(checks: &'a crate::verify::State) -> Self {
        Self {
            checks,
            ops: vec![],
            depth: 1,
            states: HashMap::new(),
            origins: vec![],
            fuel: 768,
            inline_loop: false,
            speculative: false,
        }
    }

    // Never optimize through an unchecked parameter, return or local write.
    fn annotated(&self, f: Scope<'_>, at: usize) -> bool {
        let file = match f {
            Scope::Closure(c) => c.file,
            Scope::Loop(_, file) => file,
            Scope::Program(_) | Scope::Expression => return false,
        };
        self.checks.guarded && self.checks.types.contains_key(&(file, at))
    }
    fn emit(&mut self, op: Op) -> Option<Slot> {
        if self.ops.len() >= 256 {
            return None;
        }
        let i = self.ops.len();
        self.ops.push(op);
        Some(i)
    }
    fn binary(&mut self, op: Operator, x: Slot, y: Slot) -> Option<Slot> {
        super::map::Kernel::Binary(op).operands()?;
        self.emit(Op::Binary(op, x, y))
    }
    fn function(
        &mut self,
        f: &Rc<Closure>,
        args: &[Slot],
        depth: usize,
    ) -> Option<(Vec<Slot>, bool)> {
        let scope = Scope::Closure(f);
        if self.annotated(scope, f.at) || f.is_macro {
            return None;
        }
        self.origins.push((f.file, f.at));
        self.inline(scope, &f.params, (&f.body).into(), args, depth)
    }

    fn inline(
        &mut self,
        f: Scope<'_>,
        params: &[Expr],
        body: BodyRef<'_>,
        args: &[Slot],
        depth: usize,
    ) -> Option<(Vec<Slot>, bool)> {
        if depth > 4 || params.len() > 16 {
            return None;
        }
        self.depth = self.depth.max(depth);
        let mut vars = Vars::new();
        for (i, param) in params.iter().enumerate() {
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
                    (target.ident()?, x)
                }
                _ => return None,
            };
            if vars.insert(name.to_string(), (s, true)).is_some() {
                return None;
            }
        }
        let expr = match body {
            BodyRef::Expr(expr) => expr,
            BodyRef::Block(block) => {
                let (last, code) = block.code.split_last()?;
                self.statements(code, &mut vars, f, depth)?;
                match &last.kind {
                    S::Return(Some(expr)) => expr,
                    S::If(test, yes, Some(no)) => {
                        fn tail(block: &crate::ir::Block) -> Option<&Expr> {
                            let [stmt] = block.code.as_slice() else {
                                return None;
                            };
                            let S::Return(Some(value)) = &stmt.kind else {
                                return None;
                            };
                            Some(value)
                        }
                        let (cond, a, b) =
                            self.branches(test, tail(yes)?, tail(no)?, &vars, f, depth)?;
                        return Some((vec![self.emit(Op::Select(cond, a, b))?], false));
                    }
                    _ => return None,
                }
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
        f: Scope<'_>,
        depth: usize,
    ) -> Option<()> {
        // A later declaration shadows outer bindings even on paths not taken
        // in the first iteration. Never fold a read across that TDZ.
        if code.len() > self.fuel {
            return None;
        }
        for stmt in code {
            if let S::Declare { bindings, .. } = &stmt.kind {
                for (target, _) in bindings {
                    if vars.len() >= 256
                        || vars
                            .insert(target.ident()?.into(), (Slot::MAX, false))
                            .is_some()
                    {
                        return None;
                    }
                }
            }
        }
        for stmt in code {
            self.fuel = self.fuel.checked_sub(1)?;
            match &stmt.kind {
                S::Declare { mutable, bindings } => {
                    for (target, init) in bindings {
                        if self.annotated(f, target.at) {
                            return None;
                        }
                        let name = target.ident()?;
                        let s = self.expr(init.as_ref()?, vars, f, depth)?;
                        *vars.get_mut(name)? = (s, *mutable);
                    }
                }
                S::Expr(expr) => {
                    let E::Assign(op, target, rhs) = &expr.kind else {
                        return None;
                    };
                    let name = target.ident()?;
                    let right = self.expr(rhs, vars, f, depth)?;
                    self.assign(name, vars, f, depth, |b, left| b.assigned(*op, left, right))?;
                }
                S::If(test, yes, Some(no)) => {
                    self.branch_assignment(test, yes, no, vars, f, depth)?;
                }
                S::Loop { .. } => {
                    let loop_ = stmt.counted()?;
                    let name = loop_.target.ident()?;
                    let first = number(loop_.start)?;
                    let count = loop_.trips(first, number(loop_.end)?)?;
                    let (body, stride) = (loop_.body, loop_.stride);
                    if self.annotated(f, loop_.target.at)
                        || vars.contains_key(name)
                        || first.abs() > 1e6
                        || !(1..=16).contains(&count)
                        || body
                            .code
                            .iter()
                            .any(|s| !matches!(s.kind, S::Declare { .. } | S::Expr(_) | S::If(..)))
                    {
                        return None;
                    }
                    // Inner declarations have a fresh lexical scope every trip.
                    // Only writes to pre-existing slots flow back out.
                    for i in 0..count {
                        let slot = self.emit(Op::Num(first + stride * i as f64))?;
                        let mut inner = vars.clone();
                        inner.insert(name.into(), (slot, false));
                        self.statements(&body.code, &mut inner, f, depth)?;
                        for (name, value) in vars.iter_mut() {
                            *value = inner[name];
                        }
                    }
                }
                _ => return None,
            }
        }
        Some(())
    }
    fn assigned(&mut self, op: Operator, left: Slot, right: Slot) -> Option<Slot> {
        match op.compound() {
            Some(operator) => self.binary(operator, left, right),
            None if op == Operator::Assign => Some(right),
            None => None,
        }
    }
    fn assign(
        &mut self,
        name: &str,
        vars: &mut Vars,
        f: Scope<'_>,
        depth: usize,
        value: impl FnOnce(&mut Self, Slot) -> Option<Slot>,
    ) -> Option<()> {
        if let Some((slot, mutable)) = vars.get_mut(name) {
            if !*mutable {
                return None;
            }
            *slot = value(self, *slot)?;
        } else {
            // Nested functions may never mutate a captured binding. Inlined
            // loop helpers are additionally forbidden mutable captures below.
            if self.checks.guarded
                || depth != 1
                || (!self.inline_loop && self.origins.len() > 1)
                || !f.writable(name)
            {
                return None;
            }
            let left = self.read(name, vars, f, depth)?;
            let s = value(self, left)?;
            self.states.insert(name.into(), s);
        }
        Some(())
    }
    fn read(&mut self, name: &str, vars: &Vars, f: Scope<'_>, depth: usize) -> Option<Slot> {
        if let Some((slot, _)) = vars.get(name) {
            return (*slot != Slot::MAX).then_some(*slot);
        }
        if depth == 1 {
            if let Some(slot) = self.states.get(name) {
                return Some(*slot);
            }
        }
        match f.immutable(name) {
            Some(Value::Num(n)) => self.emit(Op::Num(n)),
            _ if matches!(f, Scope::Expression) => {
                // No writes or calls can intervene between two reads.
                let slot = self.emit(Op::Arg(self.states.len()))?;
                self.states.insert(name.into(), slot);
                Some(slot)
            }
            _ if self.inline_loop && depth > 1 => None,
            _ => self.emit(Op::Read(f.owner(), name.to_string(), vec![])),
        }
    }
    fn expr(&mut self, e: &Expr, vars: &Vars, f: Scope<'_>, depth: usize) -> Option<Slot> {
        self.fuel = self.fuel.checked_sub(1)?;
        match &e.kind {
            E::Num(n) => self.emit(Op::Num(*n)),
            E::Id(name) => self.read(name, vars, f, depth),
            E::Group(v) => self.expr(v, vars, f, depth),
            E::Unary(op, v) => {
                let x = self.expr(v, vars, f, depth)?;
                match op {
                    Operator::Sub => self.emit(Op::Neg(x)),
                    Operator::Add => Some(x),
                    _ => None,
                }
            }
            E::Binary(op, l, r) => {
                let a = self.expr(l, vars, f, depth)?;
                let b = self.expr(r, vars, f, depth)?;
                self.binary(*op, a, b)
            }
            E::Choose(test, yes, no) if !self.speculative => {
                let (cond, a, b) = self.branches(test, yes, no, vars, f, depth)?;
                self.emit(Op::Select(cond, a, b))
            }
            E::Get(..) if !self.speculative => {
                if let Some(Value::Num(x)) = native(e, vars, f) {
                    return self.emit(Op::Num(x));
                }
                if self.inline_loop && depth > 1 {
                    return None;
                }
                let mut indices = vec![];
                let mut cur = e;
                while let E::Get(base, key, false) = &cur.kind {
                    indices.push(self.expr(key, vars, f, depth)?);
                    cur = base;
                }
                let name = cur.ident()?;
                if vars.contains_key(name) || self.states.contains_key(name) {
                    return None;
                }
                indices.reverse();
                self.emit(Op::Read(f.owner(), name.into(), indices))
            }
            E::Call(callee, args, false) if !self.speculative && args.len() <= 8 => {
                let xs = args
                    .iter()
                    .map(|arg| self.expr(arg, vars, f, depth))
                    .collect::<Option<Vec<_>>>()?;
                self.depth = self.depth.max(depth + 1);
                if let (Scope::Program(symbols), Some(name)) = (f, callee.ident()) {
                    if vars.contains_key(name) {
                        return None;
                    }
                    let (params, body) = symbols.helper(name)?;
                    let (out, _) = self.inline(f, params, body, &xs, depth + 1)?;
                    return Some(out[0]);
                }
                match native(callee, vars, f)? {
                    Value::Native(n) if n == "noise" && (1..=2).contains(&xs.len()) => {
                        self.emit(Op::Noise(xs[0], xs.get(1).copied()))
                    }
                    Value::Native(n) => self.emit(Op::Math(super::MathFn::resolve(&n)?, xs)),
                    Value::Function(helper)
                        if self.inline_loop
                            || (!self.origins.is_empty() && self.states.is_empty()) =>
                    {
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
