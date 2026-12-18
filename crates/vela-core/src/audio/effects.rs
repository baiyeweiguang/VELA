//! Visual-only compilation may omit evaluation only when a sound callback
//! cannot affect later declarations, drawing expressions, or the random stream.
use super::{Audio, HashMap, HashSet};
use crate::syntax::{Block, Body, Expr, ExprKind as E, Field, Stmt, StmtKind as S};
use crate::{Closure, Value};
use std::rc::Rc;

#[derive(Default)]
pub(super) struct Analysis {
    once: HashMap<usize, bool>,
    owners: HashMap<usize, String>,
    args: HashMap<usize, usize>,
    direct: HashMap<usize, String>,
    uses: HashMap<String, usize>,
}

enum Item<'a> {
    S(&'a Stmt),
    E(&'a Expr),
}

fn block<'a>(stack: &mut Vec<Item<'a>>, b: &'a Block) {
    stack.extend(b.code.iter().map(Item::S));
}

fn body<'a>(stack: &mut Vec<Item<'a>>, b: &'a Body) {
    match b {
        Body::Block(b) => block(stack, b),
        Body::Expr(e) => stack.push(Item::E(e)),
    }
}

fn walk<'a>(mut stack: Vec<Item<'a>>, mut visit: impl FnMut(&Item<'a>) -> bool) -> bool {
    while let Some(node) = stack.pop() {
        if !visit(&node) {
            return false;
        }
        match node {
            Item::S(stmt) => match &stmt.kind {
                S::Declare { bindings, .. } => {
                    for (p, v) in bindings {
                        if !matches!(p.kind, E::Id(_)) {
                            stack.push(Item::E(p));
                        }
                        stack.extend(v.iter().map(Item::E));
                    }
                }
                S::Function { params, body, .. } => {
                    stack.extend(params.iter().map(Item::E));
                    block(&mut stack, body);
                }
                S::If(cond, yes, no) => {
                    stack.push(Item::E(cond));
                    block(&mut stack, yes);
                    if let Some(b) = no {
                        block(&mut stack, b);
                    }
                }
                S::Switch(v, cases, b) => {
                    stack.push(Item::E(v));
                    block(&mut stack, b);
                    for (test, _) in cases {
                        stack.extend(test.iter().map(Item::E));
                    }
                }
                S::Loop {
                    init,
                    cond,
                    update,
                    body,
                    ..
                } => {
                    if let Some(init) = init {
                        stack.push(Item::S(init));
                    }
                    stack.extend(cond.iter().chain(update).map(Item::E));
                    block(&mut stack, body);
                }
                S::Block(b) => block(&mut stack, b),
                S::Return(Some(x)) | S::Seed(Some(x)) | S::Expr(x) | S::Literal(_, _, x) => {
                    stack.push(Item::E(x))
                }
                S::Element(_, fields, child) | S::Setting(_, fields, child) => {
                    if let Some(b) = child {
                        block(&mut stack, b);
                    }
                    for field in fields {
                        let (Field::Arg(expr) | Field::Named(_, _, expr) | Field::Spread(expr)) =
                            field;
                        stack.push(Item::E(expr));
                    }
                }
                _ => {}
            },
            Item::E(expr) => match &expr.kind {
                E::New(_, args) | E::Array(args) | E::Template(args) => {
                    stack.extend(args.iter().map(Item::E))
                }
                E::ArrayPattern(items) => stack.extend(items.iter().flatten().map(Item::E)),
                E::Call(f, args, _) => {
                    stack.push(Item::E(f));
                    stack.extend(args.iter().map(Item::E));
                }
                E::Lambda(_, params, b) => {
                    stack.extend(params.iter().map(Item::E));
                    body(&mut stack, b);
                }
                E::Object(fields) | E::ObjectPattern(fields) => {
                    for (k, v) in fields {
                        stack.extend(k.iter().map(Item::E));
                        stack.push(Item::E(v));
                    }
                }
                E::Get(x, y, _) | E::Binary(_, x, y) | E::Assign(_, x, y) | E::Default(x, y) => {
                    stack.extend([Item::E(x), Item::E(y)])
                }
                E::Choose(t, x, y) => stack.extend([Item::E(t), Item::E(x), Item::E(y)]),
                E::Chain(x)
                | E::Group(x)
                | E::Spread(x)
                | E::Unary(_, x)
                | E::Update(_, x, _)
                | E::Rest(x) => stack.push(Item::E(x)),
                _ => {}
            },
        }
    }
    true
}

impl Audio {
    pub fn analyze(&mut self, program: &Block) {
        let info = &mut self.analysis;
        // A trailing declaration outside loops/macros is unobservable even
        // with unknown calls. Static leaf elements cannot read changed cells.
        let mut pending = vec![(program, true)];
        while let Some((b, mut tail)) = pending.pop() {
            for stmt in b.code.iter().rev() {
                match &stmt.kind{
                    S::Setting(name,fields,_) if name=="!sound"=>{
                        info.once.insert(stmt.at,tail);
                        let wave=fields.iter().rev().find_map(|f|if let Field::Arg(x)=f{Some(x)}else{None});
                        if let Some(wave)=wave {
                            info.args.insert(stmt.at,wave.at);
                            if let E::Id(name)=&wave.kind {
                                info.direct.insert(stmt.at,name.clone());
                            }
                        }
                    }
                    S::Setting(_,_,Some(b))|S::Element(_,_,Some(b))|S::Block(b)=>pending.push((b,tail)),
                    S::If(_,yes,no)=>{pending.push((yes,tail));if let Some(no)=no{pending.push((no,tail));}}
                    S::Element(_,fields,None) if fields.iter().all(|f|matches!(f,Field::Arg(e)|Field::Named(_,_,e) if matches!(e.kind,E::Str(_))))=>continue,
                    _=>{}
                }
                tail = false;
            }
        }
        let mut stack = Vec::new();
        block(&mut stack, program);
        walk(stack, |item| {
            match item {
                Item::E(Expr {
                    kind: E::Id(name) | E::New(name, _),
                    ..
                }) => *info.uses.entry(name.clone()).or_default() += 1,
                Item::S(stmt) => match &stmt.kind {
                    S::Function { name, .. } => {
                        info.owners.insert(stmt.at, name.clone());
                    }
                    S::Declare {
                        mutable: false,
                        bindings,
                    } => {
                        for (p, v) in bindings {
                            if let (
                                E::Id(name),
                                Some(Expr {
                                    at,
                                    kind: E::Lambda(..),
                                }),
                            ) = (&p.kind, v)
                            {
                                info.owners.insert(*at, name.clone());
                            }
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
            true
        });
    }
}

fn deterministic_math(name: &str) -> bool {
    matches!(
        name,
        "abs"
            | "max"
            | "min"
            | "floor"
            | "ceil"
            | "round"
            | "trunc"
            | "sqrt"
            | "pow"
            | "sin"
            | "cos"
            | "tan"
            | "asin"
            | "acos"
            | "atan"
            | "atan2"
            | "hypot"
            | "log"
            | "exp"
            | "imul"
            | "sign"
            | "cbrt"
            | "log2"
            | "log10"
            | "sinh"
            | "cosh"
            | "tanh"
    )
}

impl Analysis {
    fn private(&self, at: usize, f: &Closure) -> bool {
        if !self.once.contains_key(&at) || f.file != 0 {
            return false;
        }
        if self.args.get(&at) == Some(&f.at) {
            return true;
        }
        self.owners.get(&f.at).is_some_and(|name| {
            self.direct.get(&at) == Some(name) && self.uses.get(name) == Some(&1)
        })
    }

    fn inspect(&self, f: &Closure, private: bool, pending: &mut Vec<Value>) -> bool {
        if f.params.iter().any(|p| !matches!(p.kind, E::Id(_))) {
            return false;
        }
        let mut locals = f
            .params
            .iter()
            .flat_map(Expr::binding_names)
            .collect::<HashSet<_>>();
        if let Body::Block(b) = &f.body {
            locals.extend(b.code.iter().flat_map(Stmt::binding_names));
        }
        let mut shadowed = locals.clone();
        let mut writes = HashSet::new();
        let mut calls = HashSet::new();
        let mut refs = HashMap::new();
        let mut stack = f.params.iter().map(Item::E).collect();
        body(&mut stack, &f.body);
        let simple = walk(stack, |item| {
            match item {
                Item::S(stmt) => match &stmt.kind {
                    S::Seed(_) | S::Function { .. } => return false,
                    S::Loop { kind, .. } if kind == "of" => return false,
                    S::Declare { .. } => shadowed.extend(stmt.binding_names()),
                    _ => {}
                },
                Item::E(expr) => match &expr.kind {
                    E::ArrayPattern(_) | E::Spread(_) | E::New(..) | E::Lambda(..) => return false,
                    E::Assign(_, target, _) | E::Update(_, target, _) => {
                        let E::Id(name) = &target.kind else {
                            return false;
                        };
                        writes.insert(name.as_str());
                    }
                    E::Id(name) => *refs.entry(name.as_str()).or_insert(0usize) += 1,
                    E::Call(callee, ..) => match &callee.kind {
                        E::Id(name) => {
                            calls.insert((name.as_str(), false));
                        }
                        E::Get(obj, key, false) => {
                            let (E::Id(name), E::Str(method)) = (&obj.kind, &key.kind) else {
                                return false;
                            };
                            if !deterministic_math(method) {
                                return false;
                            }
                            calls.insert((name.as_str(), true));
                        }
                        _ => return false,
                    },
                    _ => {}
                },
            }
            true
        });
        if !simple {
            return false;
        }
        for name in writes.difference(&locals) {
            if !private || self.uses.get(*name) != refs.get(*name) {
                return false;
            }
        }
        for (name, method) in calls {
            if shadowed.contains(name) {
                return false;
            }
            let Some(v) = f.env.immutable(name) else {
                return false;
            };
            if method {
                if !matches!(v,Value::Native(ref n) if n=="Math") {
                    return false;
                }
            } else {
                pending.push(v);
            }
        }
        true
    }

    pub fn can_skip(&self, file: usize, at: usize, fn_: &Value) -> bool {
        if file == 0 && self.once.get(&at) == Some(&true) {
            return true;
        }
        let mut pending = vec![fn_.clone()];
        let mut seen = HashSet::new();
        while let Some(v) = pending.pop() {
            match v {
                Value::Native(name) if name == "noise" || deterministic_math(&name) => {}
                Value::Wave(w) => {
                    if seen.insert(Rc::as_ptr(&w) as usize) {
                        pending.extend(
                            w.args
                                .iter()
                                .filter(|v| !matches!(v, Value::Num(_)))
                                .cloned(),
                        );
                    }
                }
                Value::Function(f) => {
                    if !seen.insert(Rc::as_ptr(&f) as usize) {
                        continue;
                    }
                    let private = file == 0
                        && matches!(fn_,Value::Function(first) if Rc::ptr_eq(&f,first))
                        && self.private(at, &f);
                    if seen.len() >= 64 || !self.inspect(&f, private, &mut pending) {
                        return false;
                    }
                }
                _ => return false,
            }
        }
        true
    }
}
