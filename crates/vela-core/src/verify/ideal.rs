//! Recover only a closed, effect-free arithmetic subset. Never substitute a
//! value observed in one run for an expression quantified over a parameter box.
use crate::syntax::{self, Expr, ExprKind as E, Program, StmtKind as S, Term as T};
use std::collections::HashMap;
pub type Definitions = HashMap<String, Definition>;
pub enum Definition {
    Const(T),
    Function {
        params: Vec<String>,
        locals: Vec<(String, T)>,
        body: T,
    },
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
    offsets: Vec<usize>,
    math: bool,
}
impl Lower<'_> {
    fn term(&self, e: &Expr, d: usize) -> Option<T> {
        if d > 48 {
            return None;
        }
        let sub = |e: &Expr| self.term(e, d + 1);
        Some(match &e.kind {
            E::Num(_) => {
                let text = &self.source[*self.offsets.get(e.at)?..];
                let s = syntax::token_word(text);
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
                    && matches!(&y.kind,E::Str(k) if k=="PI") =>
            {
                T::Name("π".into())
            }
            E::Unary(op, x) if matches!(op.as_str(), "-" | "+") => {
                T::Apply(op.clone(), vec![sub(x)?])
            }
            E::Binary(op, x, y) if matches!(op.as_str(), "+" | "-" | "*" | "/" | "**") => {
                T::Apply(op.clone(), vec![sub(x)?, sub(y)?])
            }
            E::Array(xs) if xs.len() <= 4 => {
                T::Apply("vector".into(), xs.iter().map(sub).collect::<Option<_>>()?)
            }
            E::Call(f, args, false) if self.math => {
                let E::Get(obj, key, false) = &f.kind else {
                    return None;
                };
                let E::Str(k) = &key.kind else { return None };
                if name(obj).as_deref() != Some("Math")
                    || !matches!(k.as_str(), "sin" | "cos" | "abs" | "min" | "max")
                {
                    return None;
                }
                T::Apply(k.clone(), args.iter().map(sub).collect::<Option<_>>()?)
            }
            _ => return None,
        })
    }
    fn function(&self, params: &[Expr], stmts: &[syntax::Stmt]) -> Option<Definition> {
        let params = params.iter().map(name).collect::<Option<Vec<_>>>()?;
        let (last, body) = stmts.split_last()?;
        let S::Return(Some(e)) = &last.kind else {
            return None;
        };
        let mut locals = Vec::new();
        for s in body {
            let S::Declare {
                mutable: false,
                bindings,
            } = &s.kind
            else {
                return None;
            };
            for (target, x) in bindings {
                locals.push((name(target)?, self.term(x.as_ref()?, 0)?))
            }
        }
        // Reject shadowed intrinsics and any read of an uninitialized local.
        fn reads(t: &T, name: &str) -> bool {
            match t {
                T::Name(n) => n == name,
                T::Apply(_, args) => args.iter().any(|a| reads(a, name)),
                _ => false,
            }
        }
        if params
            .iter()
            .chain(locals.iter().map(|(n, _)| n))
            .any(|n| matches!(n.as_str(), "Math" | "π"))
        {
            return None;
        }
        for (i, (name, _)) in locals.iter().enumerate() {
            if locals[..=i].iter().any(|(_, t)| reads(t, name)) {
                return None;
            }
        }
        Some(Definition::Function {
            params,
            locals,
            body: self.term(e, 0)?,
        })
    }
}
// Include names that cannot themselves be lowered, e.g. a mutable binding
// or an import. Otherwise the proof might silently use a built-in instead.
pub fn shadowed(p: &Program) -> Option<String> {
    let reserved_call = |name: &str| {
        matches!(
            name,
            "sin"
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

pub fn definitions(p: &Program, source: &str, spec: &syntax::Contracts) -> Definitions {
    let math = !spec.params.iter().any(|p| p.name == "Math")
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
        offsets: source.char_indices().map(|(i, _)| i).collect(),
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
                        defs.insert(n, Definition::Const(t));
                    }
                }
            }
            S::Function {
                name,
                params,
                body,
                is_macro: false,
            } => {
                if let Some(f) = lower.function(params, &body.code) {
                    defs.insert(name.clone(), f);
                }
            }
            _ => (),
        }
    }
    defs
}
