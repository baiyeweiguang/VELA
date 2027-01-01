//! Each event owns a private lifetime for its callback state. Prove direct
//! addressing conservatively. Otherwise preserve alias identity while sampling
//! sequentially, restoring every captured mutable location even after errors.
use crate::ir::walk::{body, walk, Item};
use crate::ir::{Body, ExprKind as E, LoopKind, StmtKind as S};
use crate::{Closure, Execution, Result, Value};
use std::collections::HashSet;

pub(crate) fn inspect(f: &Closure, pending: &mut Vec<Value>) -> bool {
    if f.external.is_some() {
        return false;
    }
    let mut locals = HashSet::new();
    for param in &f.params {
        let E::Id(name) = &param.kind else {
            return false;
        };
        locals.insert(name.as_str());
    }
    if let Body::Block(b) = &f.body {
        for &index in &b.declarations {
            locals.extend(b.code[index].names.iter().map(String::as_str));
        }
    }
    let mut shadowed = locals.clone();
    let mut writes = HashSet::new();
    let mut calls = HashSet::new();
    let mut stack = f.params.iter().map(Item::E).collect();
    body(&mut stack, &f.body);
    let simple = walk(stack, |item| {
        match item {
            Item::S(stmt) => match &stmt.kind {
                S::Seed(_) | S::Function { .. } => return false,
                S::Loop {
                    kind: LoopKind::ForOf,
                    ..
                } => return false,
                S::Declare { .. } => shadowed.extend(stmt.names.iter().map(String::as_str)),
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
                E::Call(callee, ..) => match &callee.kind {
                    E::Id(name) => {
                        calls.insert((name.as_str(), false));
                    }
                    E::Get(obj, key, false) => {
                        let (E::Id(name), E::Str(method)) = (&obj.kind, &key.kind) else {
                            return false;
                        };
                        if !vela_stdlib::binding::deterministic_math(method) {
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
    if !writes.is_subset(&locals) {
        return false;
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

/// Containers and cells may be reachable through multiple closures, or form
/// cycles. Save each destination once, without replacing any public handle.
fn captures(vm: &mut Execution, wave: &Value, at: usize) -> Result<Vec<Box<dyn FnOnce()>>> {
    let mut undo: Vec<Box<dyn FnOnce()>> = Vec::new();
    let mut pending = vec![wave.clone()];
    let mut seen = HashSet::new();
    let mut cells = HashSet::new();
    while let Some(v) = pending.pop() {
        if vm.is_frozen(&v) || v.identity().is_none_or(|id| !seen.insert(id)) {
            continue;
        }
        match v {
            Value::Function(f) => {
                let mut stack = f.params.iter().map(Item::E).collect();
                body(&mut stack, &f.body);
                walk(stack, |item| {
                    if let Item::E(e) = item {
                        if let E::Id(name) | E::New(name, _) = &e.kind {
                            if let Some((id, old, mutable)) = f.env.lookup(name) {
                                if cells.insert((id, name.clone())) {
                                    pending.push(old.clone());
                                    if mutable && !matches!(old, Value::Unset) {
                                        let env = f.env.clone();
                                        let name = name.clone();
                                        undo.push(Box::new(move || {
                                            env.set(&name, old, at, true)
                                                .expect("restore live binding");
                                        }));
                                    }
                                }
                            }
                        }
                    }
                    true
                });
            }
            _ if v.captured().is_some() => pending.extend(
                v.captured()
                    .unwrap()
                    .iter()
                    .filter(|v| v.may_retain())
                    .cloned(),
            ),
            Value::Array(a) => {
                vm.budget
                    .charge(at, 1, a.borrow().len().saturating_mul(32))?;
                let old = a.borrow().clone();
                pending.extend(old.iter().filter(|v| v.may_retain()).cloned());
                undo.push(Box::new(move || *a.borrow_mut() = old));
            }
            Value::Object(o) => {
                vm.budget
                    .charge(at, 1, o.borrow().len().saturating_mul(64))?;
                let old = o.borrow().clone();
                pending.extend(old.values().filter(|v| v.may_retain()).cloned());
                undo.push(Box::new(move || *o.borrow_mut() = old));
            }
            Value::Collection(c) => {
                let old = c.borrow().clone();
                pending.extend(old.references().filter(|v| v.may_retain()).cloned());
                undo.push(Box::new(move || *c.borrow_mut() = old));
            }
            Value::Cursor(c) => {
                let old = c.borrow().clone();
                pending.push(old.source.clone());
                undo.push(Box::new(move || *c.borrow_mut() = old));
            }
            _ => {}
        }
    }
    Ok(undo)
}

pub(crate) fn isolated<T>(
    vm: &mut Execution,
    wave: &Value,
    at: usize,
    stream_offset: Option<u64>,
    render: impl FnOnce(&mut Execution) -> Result<T>,
) -> Result<T> {
    let undo = if stream_offset.is_none() {
        vec![]
    } else {
        captures(vm, wave, at)?
    };
    let stream = (
        vm.random.seed,
        vm.random.active_seed,
        vm.random.random_position,
        vm.random.random_calls,
        vm.observation.stream,
    );
    if let Some(offset) = stream_offset {
        vm.random.random_position = 0;
        vm.observation.stream = vm.observation.stream.wrapping_add(offset);
    }
    let result = render(vm);
    for restore in undo {
        restore();
    }
    (
        vm.random.seed,
        vm.random.active_seed,
        vm.random.random_position,
        vm.random.random_calls,
        vm.observation.stream,
    ) = stream;
    result
}
