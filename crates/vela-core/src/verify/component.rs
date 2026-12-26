//! Module-local ideal checks and closed symbolic exports. A library never
//! receives the caller's inputs or borrows its unqualified helper names.
use super::{
    ideal::{self, Definition, Definitions},
    Claim, Domain, Program, Result, Scope, State, StmtKind, Vm,
};
use crate::syntax::{Expr, ExprKind, Set, Term as T};
use serde_json::json;
use std::collections::HashSet;

type Links = [(String, usize, String)];
fn qualified(file: usize, key: &str) -> String {
    format!("@{file}:{key}")
}

fn bind(defs: &mut Definitions, imports: &Links) {
    for (alias, dep, key) in imports {
        if let Some(d) = defs.get(&qualified(*dep, key)).cloned() {
            defs.insert(alias.clone(), d);
        }
    }
}

fn close(def: &mut Definition, file: usize, calls: &HashSet<String>) {
    fn rename(t: &mut T, file: usize, bound: &HashSet<String>, calls: &HashSet<String>) {
        match t {
            T::Name(k)
                if !bound.contains(k)
                    && !matches!(k.as_str(), "π" | "sampleRate" | "true" | "false") =>
            {
                *k = qualified(file, k);
            }
            T::Guard(_, x) => rename(x, file, bound, calls),
            T::Apply(k, args) => {
                if calls.contains(k) {
                    *k = qualified(file, k)
                }
                for t in args {
                    rename(t, file, bound, calls)
                }
            }
            T::Chain(_, args) => {
                for t in args {
                    rename(t, file, bound, calls)
                }
            }
            _ => (),
        }
    }
    let mut bound = HashSet::new();
    match def {
        Definition::Const { value, .. } => rename(value, file, &bound, calls),
        Definition::Function {
            params,
            locals,
            body,
        } => {
            bound.extend(params.iter().cloned());
            for (k, t) in locals {
                rename(t, file, &bound, calls);
                bound.insert(k.clone());
            }
            rename(body, file, &bound, calls);
        }
    }
}

// Eligibility is independent of the proof budget. Even if we cannot
// enumerate a component, its signature must remain in the report and baseline.
fn signature<'a>(
    state: &'a State,
    file: usize,
    params: &'a [Expr],
) -> Option<Vec<(&'a str, &'a Domain)>> {
    params
        .iter()
        .map(|arg| {
            let arg = ideal::parameter(arg);
            let ExprKind::Id(key) = &arg.kind else {
                return None;
            };
            let d = state.types.get(&(file, arg.at))?;
            (d.dim() == 0 && d.bounds.is_some()).then_some((key.as_str(), d.as_ref()))
        })
        .collect()
}

fn argument(domain: &Domain, key: &str) -> super::Check<Set> {
    let (a, l, b, h) = domain.bounds.ok_or("Missing parameter bounds")?;
    if domain.kind == "ℝ" {
        let number = |x: f64| Box::new(T::Number(x.to_string()));
        return Ok(Set::Range(number(a), l, number(b), h));
    }
    if a.abs() > 9007199254740991. || b.abs() > 9007199254740991. {
        return Err(format!(
            "Integer bounds for {key} exceed the safe integer range"
        ));
    }
    let mut lo = a.ceil() + f64::from(!l && a.fract() == 0.);
    if domain.kind == "ℕ" {
        lo = lo.max(0.)
    }
    let hi = b.floor() - f64::from(!h && b.fract() == 0.);
    if hi < lo {
        return Err(format!("Empty integer domain for {key}"));
    }
    if hi - lo > 4096. {
        return Err(format!(
            "Integer domain for {key} exceeds the enumeration budget"
        ));
    }
    Ok(Set::Integers {
        first: lo as i64,
        count: (hi - lo) as usize + 1,
    })
}

fn obligation(name: &str, params: &[(&str, &Domain)]) -> super::Check<T> {
    if params.len() > 16 {
        return Err("Component proof supports at most 16 parameters".into());
    }
    let mut inputs = vec![];
    let mut binders = vec![];
    for (key, d) in params {
        let symbol = format!("{name}.{key}");
        let set = argument(d, &symbol)?;
        inputs.push(T::Name(symbol.clone()));
        binders.push((symbol, set));
    }
    let mut term = T::Apply("@defined".into(), vec![T::Apply(name.into(), inputs)]);
    // These generated domains are independent and universally quantified.
    // The affine solver binds the leading real ranges before enumerating
    // integers. Keep the actual call arguments in source order.
    binders.sort_by_key(|(_, set)| matches!(set, Set::Integers { .. }));
    for (k, set) in binders.into_iter().rev() {
        term = T::Quantify(true, vec![k], set, Box::new(term));
    }
    Ok(term)
}
impl State {
    // Check every bounded, fully annotated component even if the current
    // drawing never invokes it. The Guard in the body checks the result.
    pub(super) fn obligations(&mut self, p: &Program, file: usize) {
        for stmt in &p.block.code {
            match &stmt.kind {
                StmtKind::Declare {
                    mutable: false,
                    bindings,
                } => {
                    for (target, _) in bindings {
                        if let (ExprKind::Id(name), Some(d)) =
                            (&target.kind, self.types.get(&(file, target.at)))
                        {
                            if d.dim() == 0 {
                                self.spec.claims.push(d.obligation(target.at, name));
                            }
                        }
                    }
                }
                StmtKind::Function {
                    name,
                    is_macro: false,
                    params,
                    ..
                } => {
                    let Some(output) = self.types.get(&(file, stmt.at)) else {
                        continue;
                    };
                    let Some(args) = signature(self, file, params) else {
                        continue;
                    };
                    let domains: Vec<_> = args
                        .iter()
                        .map(|(key, d)| format!("{key}: {}", d.label()))
                        .collect();
                    let term = obligation(name, &args).unwrap_or_else(|reason| {
                        T::Apply(
                            "@unknown".into(),
                            vec![T::Name(name.clone()), T::String(reason)],
                        )
                    });
                    self.spec.claims.push(Claim {
                        at: stmt.at,
                        observations: vec![],
                        source: format!("{name}({}): {}", domains.join(", "), output.label()),
                        scope: Scope::Ideal,
                        term,
                    });
                }
                _ => (),
            }
        }
    }
}
impl Vm {
    pub(crate) fn component(
        &mut self,
        file: usize,
        p: &Program,
        imports: &Links,
        needed: bool,
    ) -> Result<()> {
        if !needed {
            return Ok(());
        }
        if file == 0 {
            bind(&mut self.verification.definitions, imports);
            return Ok(());
        }
        let mut caller = std::mem::take(&mut self.verification);
        let state = &mut self.verification;
        state.types = std::mem::take(&mut caller.types);
        state.spec = p.contracts.clone();
        state.array_writes = caller.array_writes.clone();
        state.shadowed = ideal::shadowed(p);
        let own = ideal::definitions(p, &self.sources[file].text, file, state);
        let mut calls: HashSet<_> = p
            .block
            .code
            .iter()
            .flat_map(|s| s.binding_names())
            .map(String::from)
            .collect();
        calls.extend(imports.iter().map(|(k, _, _)| k.clone()));
        let mut linked = std::mem::take(&mut caller.definitions);
        bind(&mut linked, imports);
        linked.extend(own);
        state.definitions = linked;
        if !state.spec.claims.is_empty() {
            state.obligations(p, file);
            let contract = super::proof::contract(state);
            let file_name = self.project_path(file)?;
            caller
                .components
                .push(json!({"file":file_name,"contract":contract}));
            self.verify_pass(None, None, false)?;
        }
        let state = &mut self.verification;
        let mut closed = Definitions::new();
        for (key, mut def) in state.definitions.drain() {
            if key.starts_with('@') {
                closed.insert(key, def);
            } else if state.shadowed.is_none() {
                if !imports.iter().any(|(alias, _, _)| alias == &key) {
                    close(&mut def, file, &calls)
                }
                closed.insert(qualified(file, &key), def);
            }
        }
        caller.definitions = closed;
        caller.types = std::mem::take(&mut state.types);
        caller.results.append(&mut state.results);
        self.verification = caller;
        Ok(())
    }
}
