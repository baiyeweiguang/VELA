//! A pure numeric call produces the same value graph as its expression
//! written at the call site. Substitute actual registers in lexical scope.
//! Unsupported bodies decline specialization before executing any user code.
use super::*;

use ir::BodyRef as Body;

#[derive(Clone, Copy)]
pub(super) struct Function<'a> {
    file: usize,
    file_scope: bool,
    params: &'a [Expr],
    body: Body<'a>,
}

impl<'s> Builder<'s> {
    // Register numbers are shared, names are lexical. Imports copy only a
    // register or a function with its defining file, including alias chains.
    pub(super) fn link(&mut self, graph: &'s crate::modules::Graph) -> Option<()> {
        for &file in &graph.order {
            self.file = file;
            let unit = &graph.units[file];
            let p = &unit.program;
            // Only VELA modules with no external initializers or additional
            // verification obligations can be replaced by a numeric graph.
            if p.imports.iter().any(|i| !i.path.ends_with(".vela"))
                || !p.contracts.annotations.is_empty()
                || !p.contracts.claims.is_empty()
            {
                return None;
            }
            for (alias, dep, export) in &unit.imports {
                if matches!(alias.as_str(), "Math" | "time") {
                    return None;
                }
                let origin = &self.namespaces[*dep];
                if let Some(&f) = origin.functions.get(export.as_str()) {
                    self.namespaces[file].functions.insert(alias, f);
                } else {
                    let reg = *origin.globals.get(export.as_str())?;
                    self.namespaces[file].globals.insert(alias, reg);
                }
            }
            if file == 0 {
                break;
            }
            self.functions(&p.block.code, true)?;
            for stmt in &p.block.code {
                if !self.definition(stmt)? {
                    self.statement(stmt, 0, &mut Block::new())?;
                }
            }
        }
        self.reads.clear();
        Some(())
    }

    pub(super) fn functions(&mut self, code: &'s [Stmt], file_scope: bool) -> Option<()> {
        for stmt in code {
            if !file_scope {
                for key in &stmt.names {
                    self.svg_locals.insert(key);
                }
            }
            if let S::Function {
                name,
                params,
                body,
                is_macro: false,
                external: false,
            } = &stmt.kind
            {
                if matches!(name.as_str(), "Math" | "time")
                    || self.namespaces[self.file]
                        .globals
                        .contains_key(name.as_str())
                {
                    return None;
                }
                if self.namespaces[self.file]
                    .functions
                    .insert(
                        name,
                        Function {
                            file: self.file,
                            file_scope,
                            params,
                            body: Body::Block(body),
                        },
                    )
                    .is_some()
                {
                    return None;
                }
            }
        }
        Some(())
    }

    pub(super) fn definition(&mut self, stmt: &'s Stmt) -> Option<bool> {
        if matches!(
            stmt.kind,
            S::Function {
                is_macro: false,
                ..
            }
        ) {
            return Some(true);
        }
        let S::Declare {
            mutable: false,
            bindings,
        } = &stmt.kind
        else {
            return Some(false);
        };
        let [(
            id,
            Some(Expr {
                kind: E::Lambda(name, params, body),
                ..
            }),
        )] = bindings.as_slice()
        else {
            return Some(false);
        };
        let key = binding(id)?;
        if !name.is_empty() || self.namespaces[self.file].globals.contains_key(key) {
            return None;
        }
        self.namespaces[self.file]
            .functions
            .insert(
                key,
                Function {
                    file: self.file,
                    file_scope: self.file_scope,
                    params,
                    body: body.into(),
                },
            )
            .is_none()
            .then_some(true)
    }

    pub(super) fn inline(&mut self, key: &'s str, args: &'s [Expr], depth: usize) -> Option<Reg> {
        if self.scopes.iter().any(|s| s.contains_key(key))
            || (self.file == 0 && self.file_scope && self.svg_locals.contains(key))
        {
            return None;
        }
        let f = *self.namespaces[self.file].functions.get(key)?;
        if f.params.len() != args.len() {
            return None;
        }
        self.step(depth)?;
        let mut scope = Scope::new();
        for (param, arg) in f.params.iter().zip(args) {
            let reg = self.expr(arg, depth + 1)?;
            if scope.insert(binding(param)?, reg).is_some() {
                return None;
            }
        }
        // A local with the same spelling in the caller never shadows a
        // lexical capture. Depth and work limits bound recursive expansion.
        self.inlined = true;
        let saved = std::mem::replace(&mut self.scopes, vec![scope]);
        let file_scope = std::mem::replace(&mut self.file_scope, f.file_scope);
        let file = std::mem::replace(&mut self.file, f.file);
        let result = match f.body {
            Body::Expr(e) => self.expr(e, depth + 1),
            Body::Block(b) => self.returning(b, depth + 1),
        };
        self.file_scope = file_scope;
        self.file = file;
        self.scopes = saved;
        result
    }

    fn returning(&mut self, body: &'s ir::Block, depth: usize) -> Option<Reg> {
        self.step(depth)?;
        self.enter(body, Scope::new())?;
        let mut code = body.code.iter();
        let value = loop {
            let stmt = code.next()?;
            match &stmt.kind {
                S::Declare {
                    mutable: false,
                    bindings,
                } => self.declare(bindings, depth, false)?,
                S::Return(Some(e)) => break self.expr(e, depth + 1)?,
                S::If(test, yes, no) => {
                    let cond = self.expr(test, depth + 1)?;
                    let a = self.returning(yes, depth + 1)?;
                    let b = if let Some(no) = no {
                        self.returning(no, depth + 1)?
                    } else {
                        let S::Return(Some(e)) = &code.next()?.kind else {
                            return None;
                        };
                        self.expr(e, depth + 1)?
                    };
                    break self.select(stmt.byte, cond, a, b)?;
                }
                _ => return None,
            }
        };
        self.scopes.pop();
        Some(value)
    }
}

impl crate::runtime::numeric::Lexical for Builder<'_> {
    fn writable(&self, key: &str) -> bool {
        self.mutable.contains(key)
    }

    fn helper(&self, key: &str) -> Option<(&[Expr], Body<'_>)> {
        let f = self.namespaces[0].functions.get(key)?;
        (f.file_scope && f.file == 0 && !self.svg_locals.contains(key))
            .then_some((f.params, f.body))
    }
}
