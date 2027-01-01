//! Recover only a closed, effect-free arithmetic subset. Never substitute a
//! value observed in one run for an expression quantified over a parameter box.
use crate::{
    frontend::{self, Term as T},
    ir::{self, Expr, ExprKind as E, Program, StmtKind as S},
};
use std::collections::{BTreeMap, HashMap};
// In ordinary code these operators coerce arrays. Only the corresponding
// contract operators may construct a vector sum, difference or chord.
pub(super) const JS_ADD: &str = "@js+";
pub(super) const JS_SUB: &str = "@js-";

pub type Definitions = HashMap<String, Definition>;
#[derive(serde::Serialize, Clone)]
pub enum Definition {
    Const {
        value: T,
        scalar_only: bool,
    },
    Function {
        params: Vec<String>,
        locals: Vec<(String, T)>,
        body: T,
    },
}
// Rational, polynomial and derivative proofs bind calls in identical order.
impl Definition {
    pub(super) fn invoke<V, E>(
        &self,
        args: impl ExactSizeIterator<Item = V>,
        arity: impl FnOnce() -> E,
        mut eval: impl FnMut(&T, &BTreeMap<String, V>) -> Result<V, E>,
    ) -> Result<V, E> {
        let Self::Function {
            params,
            locals,
            body,
        } = self
        else {
            return Err(arity());
        };
        if params.len() != args.len() {
            return Err(arity());
        }
        let mut env: BTreeMap<_, _> = params.iter().cloned().zip(args).collect();
        for (key, term) in locals {
            let value = eval(term, &env)?;
            env.insert(key.clone(), value);
        }
        eval(body, &env)
    }
}
// The proof supplies each parameter explicitly. Calls with omitted
// arguments still fail the arity check and never evaluate a default here.
pub(super) fn parameter(arg: &Expr) -> &Expr {
    if let E::Default(target, _) = &arg.kind {
        target
    } else {
        arg
    }
}
fn name(expr: &Expr) -> Option<String> {
    if let E::Id(s) = &expr.kind {
        Some(s.clone())
    } else {
        None
    }
}
struct Lower<'s> {
    source: &'s str,
    math: bool,
    file: usize,
    types: &'s HashMap<(usize, usize), std::rc::Rc<frontend::Domain>>,
    functions: std::collections::HashSet<String>,
}
impl Lower<'_> {
    fn guarded(&self, at: usize, t: T) -> T {
        match self.types.get(&(self.file, at)) {
            Some(d) => T::Guard((**d).clone(), Box::new(t)),
            None => t,
        }
    }
    fn term(&self, e: &Expr, d: usize) -> Option<T> {
        if d > 48 {
            return None;
        }
        let sub = |e: &Expr| self.term(e, d + 1);
        Some(match &e.kind {
            E::Num(_) => {
                let text = self.source.get(e.byte..)?;
                let s = frontend::token_word(text);
                let suffix = &text[s.len()..];
                let n = suffix.bytes().take_while(u8::is_ascii_alphabetic).count();
                if !matches!(&suffix[..n], "" | "hz" | "s" | "ms") {
                    return None;
                }
                T::Number(text[..s.len() + n].into())
            }
            // π is a mathematical constant only inside contracts. In a JS
            // function only an unshadowed Math.PI can introduce that constant.
            E::Id(s) if s != "π" => T::Name(s.clone()),
            E::Group(x) => sub(x)?,
            E::Get(x, y, false)
                if self.math
                    && name(x).as_deref() == Some("Math")
                    && matches!(&y.kind,E::Str(k) if k.as_ref()=="PI") =>
            {
                T::Name("π".into())
            }
            E::Unary(op, x) if matches!(op.as_str(), "-" | "+") => {
                T::Apply(op.as_str().to_owned(), vec![sub(x)?])
            }
            E::Binary(op, x, y) if matches!(op.as_str(), "+" | "-" | "*" | "/" | "**") => {
                let op = match op.as_str() {
                    "+" => JS_ADD,
                    "-" => JS_SUB,
                    other => other,
                };
                T::Apply(op.into(), vec![sub(x)?, sub(y)?])
            }
            E::Choose(test, yes, no) => T::Apply("?".into(), vec![sub(test)?, sub(yes)?, sub(no)?]),
            E::Binary(op, a, b)
                if matches!(op.as_str(), "<" | "<=" | ">" | ">=" | "===" | "!==") =>
            {
                T::Chain(vec![op.as_str().to_owned()], vec![sub(a)?, sub(b)?])
            }
            E::Binary(op, a, b) if op == "&&" || op == "||" => {
                T::Apply(op.as_str().to_owned(), vec![sub(a)?, sub(b)?])
            }
            E::Get(obj, key, false) => T::Apply("[]".into(), vec![sub(obj)?, sub(key)?]),
            E::Call(f, args, false) if matches!(&f.kind,E::Id(n) if self.functions.contains(n)) => {
                T::Apply(name(f)?, args.iter().map(sub).collect::<Option<_>>()?)
            }
            E::Array(xs) if xs.len() <= 64 => {
                T::Apply("vector".into(), xs.iter().map(sub).collect::<Option<_>>()?)
            }
            E::Call(f, args, false) if self.math => {
                let E::Get(obj, key, false) = &f.kind else {
                    return None;
                };
                let E::Str(k) = &key.kind else { return None };
                if name(obj).as_deref() != Some("Math")
                    || !matches!(k.as_ref(), "sin" | "cos" | "sqrt" | "abs" | "min" | "max")
                {
                    return None;
                }
                T::Apply(k.to_string(), args.iter().map(sub).collect::<Option<_>>()?)
            }
            _ => return None,
        })
    }
    fn tail(&self, code: &[ir::Stmt], depth: usize) -> Option<T> {
        if depth > 24 {
            return None;
        }
        let (first, rest) = code.split_first()?;
        match &first.kind {
            S::Return(Some(e)) if rest.is_empty() => self.term(e, 0),
            S::If(test, a, b) => {
                let yes = self.tail(&a.code, depth + 1)?;
                let no = match b {
                    Some(b) if rest.is_empty() => self.tail(&b.code, depth + 1)?,
                    None => self.tail(rest, depth + 1)?,
                    _ => return None,
                };
                Some(T::Apply("?".into(), vec![self.term(test, 0)?, yes, no]))
            }
            _ => None,
        }
    }
    fn function(&self, at: usize, args: &[Expr], stmts: &[ir::Stmt]) -> Option<Definition> {
        let params = args
            .iter()
            .map(parameter)
            .map(name)
            .collect::<Option<Vec<_>>>()?;
        let mut locals = Vec::new();
        let mut rest = stmts;
        while let Some((s, tail)) = rest.split_first() {
            let S::Declare {
                mutable: false,
                bindings,
            } = &s.kind
            else {
                break;
            };
            for (target, x) in bindings {
                locals.push((
                    name(target)?,
                    self.guarded(target.at, self.term(x.as_ref()?, 0)?),
                ));
            }
            rest = tail;
        }
        let body = self.guarded(at, self.tail(rest, 0)?);
        // Do not fold through a shadowed callable or an uninitialized local.
        if params
            .iter()
            .chain(locals.iter().map(|(n, _)| n))
            .any(|n| matches!(n.as_str(), "Math" | "π") || self.functions.contains(n))
        {
            return None;
        }
        for (i, (key, _)) in locals.iter().enumerate() {
            if locals[..=i]
                .iter()
                .any(|(_, t)| t.terms().any(|v| matches!(v,T::Name(k) if k==key)))
            {
                return None;
            }
        }
        let mut checks = vec![];
        for (arg, key) in args.iter().map(parameter).zip(&params) {
            if self.types.contains_key(&(self.file, arg.at)) {
                checks.push((key.clone(), self.guarded(arg.at, T::Name(key.clone()))));
            }
        }
        checks.extend(locals);
        Some(Definition::Function {
            params,
            locals: checks,
            body,
        })
    }
}
// Include names that cannot themselves be lowered, e.g. a mutable binding
// or an import. Otherwise the proof might silently use a built-in instead.
pub fn shadowed(p: &Program) -> Option<String> {
    let reserved_call = |name: &str| {
        matches!(
            name,
            "sqrt"
                | "sin"
                | "cos"
                | "norm"
                | "abs"
                | "min"
                | "max"
                | "vector"
                | "px"
                | "ms"
                | "hz"
                | "s"
                | "frameError"
        )
    };
    let reserved_value = |name: &str| matches!(name, "π" | "sampleRate");
    for (_, name, _) in p.imports.iter().flat_map(|m| &m.names) {
        if reserved_value(name) || reserved_call(name) {
            return Some(name.clone());
        }
    }
    for stmt in &p.block.code {
        for name in stmt.binding_names() {
            if reserved_value(name)
                || matches!(stmt.kind, S::Function { .. }) && reserved_call(name)
            {
                return Some(name.to_owned());
            }
        }
    }
    None
}

pub fn definitions(p: &Program, source: &str, file: usize, state: &super::State) -> Definitions {
    let math = !state.spec.params.iter().any(|p| p.name == "Math")
        && !p
            .block
            .code
            .iter()
            .any(|s| s.binding_names().contains(&"Math"))
        && !p
            .imports
            .iter()
            .any(|i| i.names.iter().any(|(_, n, _)| n == "Math"));
    let lower = Lower {
        source,
        file,
        types: &state.types,
        functions: p
            .block
            .code
            .iter()
            .filter_map(|stmt| {
                if let S::Function {
                    name,
                    is_macro: false,
                    ..
                } = &stmt.kind
                {
                    Some(name.clone())
                } else {
                    None
                }
            })
            .chain(
                p.imports
                    .iter()
                    .filter(|m| m.path.ends_with(".vela"))
                    .flat_map(|i| i.names.iter().map(|(_, n, _)| n.clone())),
            )
            .collect(),
        math,
    };
    let mut defs = HashMap::new();
    for s in &p.block.code {
        match &s.kind {
            S::Declare {
                mutable: false,
                bindings,
            } => {
                for (target, x) in bindings {
                    if let (Some(n), Some(t)) =
                        (name(target), x.as_ref().and_then(|x| lower.term(x, 0)))
                    {
                        defs.insert(
                            n,
                            Definition::Const {
                                value: t,
                                scalar_only: state.array_writes.may_write(file, target.at),
                            },
                        );
                    }
                }
            }
            S::Function {
                name,
                params,
                body,
                is_macro: false,
                external: false,
            } => {
                if let Some(f) = lower.function(s.at, params, &body.code) {
                    defs.insert(name.clone(), f);
                }
            }
            _ => (),
        }
    }
    defs
}
