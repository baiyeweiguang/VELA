//! A const binding freezes a reference, not its contents. Scan every branch
//! and module, including paths that the current parameter values did not take.
use super::{Program, State};
use crate::syntax::{
    walk::{block, walk, Item},
    Expr, ExprKind as E, StmtKind as S,
};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct ArrayWrites {
    targets: HashSet<(usize, usize)>,
    indirect: bool,
}

impl ArrayWrites {
    pub(super) fn may_write(&self, file: usize, at: usize) -> bool {
        self.indirect || self.targets.contains(&(file, at))
    }
}

fn ungroup(mut expr: &Expr) -> &Expr {
    while let E::Group(x) | E::Chain(x) = &expr.kind {
        expr = x;
    }
    expr
}

// Only a unique top-level const initialized with a fresh allocation can
// be written without potentially invalidating a different captured array.
fn direct_writes(p: &Program) -> Option<Vec<usize>> {
    let mut fresh = HashMap::new();
    for s in &p.block.code {
        if let S::Declare {
            mutable: false,
            bindings,
        } = &s.kind
        {
            for (target, init) in bindings {
                if let (E::Id(name), Some(E::Array(_) | E::Object(_))) =
                    (&target.kind, init.as_ref().map(|x| &ungroup(x).kind))
                {
                    fresh.insert(name.as_str(), (s.at, target.at));
                }
            }
        }
    }
    let mut writes = HashSet::new();
    let mut stack = Vec::new();
    block(&mut stack, &p.block);
    let direct = walk(stack, |node| {
        match node {
            Item::S(s) => {
                for key in s.binding_names() {
                    if fresh.get(key).is_some_and(|(at, _)| *at != s.at) {
                        fresh.remove(key);
                    }
                }
                if let S::Function { params, .. } = &s.kind {
                    for key in params.iter().flat_map(Expr::binding_names) {
                        fresh.remove(key);
                    }
                }
            }
            Item::E(e) => {
                let receiver = match &e.kind {
                    E::Lambda(_, params, _) => {
                        for key in params.iter().flat_map(Expr::binding_names) {
                            fresh.remove(key);
                        }
                        return true;
                    }
                    E::Assign(_, target, _) | E::Update(_, target, _) => {
                        match &ungroup(target).kind {
                            E::Id(_) => return true,
                            E::Get(obj, ..) => obj,
                            _ => return false,
                        }
                    }
                    E::Unary(op, _) if op == "delete" => return false,
                    E::Call(f, ..) => {
                        let E::Get(obj, key, _) = &ungroup(f).kind else {
                            return true;
                        };
                        // A computed method name may select a mutator.
                        if matches!(&key.kind, E::Str(k) if !crate::builtins::ARRAY_MUTATORS.contains(&k.as_str()))
                        {
                            return true;
                        }
                        obj
                    }
                    _ => return true,
                };
                let E::Id(name) = &ungroup(receiver).kind else {
                    return false;
                };
                writes.insert(name.as_str());
            }
        }
        true
    });
    if !direct {
        return None;
    }
    writes
        .into_iter()
        .map(|k| fresh.get(k).map(|(_, at)| *at))
        .collect()
}

impl State {
    pub(crate) fn analyze_writes<'a>(&mut self, programs: impl Iterator<Item = &'a Program>) {
        let mut writes = ArrayWrites::default();
        for (file, p) in programs.enumerate() {
            let Some(targets) = direct_writes(p) else {
                writes.indirect = true;
                break;
            };
            writes
                .targets
                .extend(targets.into_iter().map(|at| (file, at)));
        }
        self.array_writes = writes.into();
    }
}
