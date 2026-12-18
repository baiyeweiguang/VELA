//! Lexical declaration instantiation and statement control flow.
use crate::syntax::{Block, Body, Stmt, StmtKind as S};
use crate::{Closure, Env, Error, Flow, Result, Value, Vm};
use std::rc::Rc;

impl Vm {
    fn declaration(&self, stmt: &Stmt, env: &Env) -> Value {
        let S::Function {
            name,
            params,
            body,
            is_macro,
        } = &stmt.kind
        else {
            unreachable!()
        };
        Value::Function(Rc::new(Closure {
            name: name.clone(),
            params: params.clone(),
            body: Body::Block(body.clone()),
            env: env.clone(),
            is_macro: *is_macro,
            at: stmt.at,
            file: self.file,
        }))
    }

    pub(crate) fn scope(&mut self, block: &Block, parent: &Env) -> Result<Env> {
        let env = Env::new(Some(parent.clone()));
        let mut count = 0;
        for stmt in &block.code {
            match &stmt.kind {
                S::Function { name, is_macro, .. } => {
                    let value = if *is_macro {
                        Value::Unset
                    } else {
                        self.declaration(stmt, &env)
                    };
                    env.define(name, value, false);
                    count += 1;
                }
                S::Declare { mutable, .. } => {
                    for name in stmt.binding_names() {
                        env.define(name, Value::Unset, *mutable);
                        count += 1;
                    }
                }
                _ => {}
            }
        }
        self.charge(block.code.first().map_or(0, |s| s.at), 1, 96 + 96 * count)?;
        Ok(env)
    }

    pub(crate) fn execute(&mut self, block: &Block, parent: &Env, visual: bool) -> Result<Flow> {
        stacker::maybe_grow(128 * 1024, 2 * 1024 * 1024, || {
            let env = self.scope(block, parent)?;
            self.run_block(block, &env, visual)
        })
    }

    pub(crate) fn run_block(&mut self, block: &Block, env: &Env, visual: bool) -> Result<Flow> {
        self.run_statements(&block.code, env, visual)
            .map_err(|mut error| {
                self.capture(&mut error, env);
                error
            })
    }

    fn run_statements(&mut self, code: &[Stmt], env: &Env, visual: bool) -> Result<Flow> {
        for stmt in code {
            let flow = self.statement(stmt, env, visual)?;
            if !matches!(flow, Flow::Next) {
                return Ok(flow);
            }
        }
        Ok(Flow::Next)
    }

    pub(crate) fn statement_uncached(
        &mut self,
        stmt: &Stmt,
        env: &Env,
        visual: bool,
    ) -> Result<Flow> {
        let at = stmt.at;
        self.charge(at, 1, 0)?;
        let kind = match &stmt.kind {
            S::Function {
                is_macro: false, ..
            } => return Ok(Flow::Next),
            S::Function { name, .. } => {
                self.macro_ns.insert(
                    (self.file, at),
                    self.namespaces.last().cloned().unwrap_or_default(),
                );
                env.set(name, self.declaration(stmt, env), at, true)?;
                "macro"
            }
            S::Declare { mutable, bindings } => {
                if bindings.len() > 1 {
                    self.charge(at, bindings.len() - 1, 0)?;
                }
                for (pattern, init) in bindings {
                    let value = init
                        .as_ref()
                        .map(|node| self.eval(node, env))
                        .transpose()?
                        .unwrap_or_default();
                    self.init(pattern, value, env)?;
                }
                if *mutable {
                    "let"
                } else {
                    "const"
                }
            }
            S::Expr(expr) => {
                self.eval_stmt_expr(expr, env, visual)?;
                "expr"
            }
            S::Seed(seed) => {
                let value = seed.as_ref().map(|expr| self.eval(expr, env)).transpose()?;
                self.set_seed(value, seed.as_ref().map_or(at, |expr| expr.at))?;
                "seed"
            }
            S::Break => return Ok(Flow::Break),
            S::Continue => return Ok(Flow::Continue),
            S::Return(expr) => {
                return Ok(Flow::Return(
                    expr.as_ref()
                        .map(|e| self.eval(e, env))
                        .transpose()?
                        .unwrap_or_default(),
                ))
            }
            S::Block(block) => {
                let flow = self.execute(block, env, visual)?;
                if !matches!(flow, Flow::Next) {
                    return Ok(flow);
                }
                "block"
            }
            S::If(cond, yes, no) => {
                let branch = if self.eval(cond, env)?.truth() {
                    Some(yes)
                } else {
                    no.as_ref()
                };
                if let Some(body) = branch {
                    let flow = self.execute(body, env, visual)?;
                    if !matches!(flow, Flow::Next) {
                        return Ok(flow);
                    }
                }
                "if"
            }
            S::Switch(input, cases, body) => {
                let value = self.eval(input, env)?;
                let local = self.scope(body, env)?;
                let mut start = body.code.len();
                for (test, index) in cases {
                    if let Some(expr) = test {
                        if value.equal(&self.eval(expr, &local)?) {
                            start = *index;
                            break;
                        }
                    } else {
                        start = *index;
                    }
                }
                let flow = self.run_statements(&body.code[start..], &local, visual)?;
                if !matches!(flow, Flow::Next | Flow::Break) {
                    return Ok(flow);
                }
                "switch"
            }
            S::Loop { .. } => {
                let flow = self.run_loop(stmt, env, visual)?;
                if !matches!(flow, Flow::Next) {
                    return Ok(flow);
                }
                "loop"
            }
            _ if visual => return self.emit(stmt, env),
            _ => {
                return Err(Error::new(
                    at,
                    "E_MACRO_CONTEXT",
                    "Cannot emit visual statements inside a function",
                ))
            }
        };
        if visual {
            self.computed(kind, at)?;
        }
        Ok(Flow::Next)
    }

    fn run_loop(&mut self, stmt: &Stmt, parent: &Env, visual: bool) -> Result<Flow> {
        let S::Loop {
            kind,
            init,
            cond,
            update,
            body,
        } = &stmt.kind
        else {
            unreachable!()
        };
        let at = stmt.at;
        let mut env = Env::new(Some(parent.clone()));
        let mut names = Vec::new();
        let mut mutable = false;
        let mut item_pattern = None;
        if let Some(initial) = init {
            if let S::Declare {
                mutable: writable,
                bindings,
            } = &initial.kind
            {
                names = initial.binding_names();
                mutable = *writable;
                item_pattern = bindings.first().map(|(pattern, _)| pattern);
                for name in &names {
                    env.define(name, Value::Unset, mutable);
                }
            }
            if kind != "of" {
                self.statement(initial, &env, visual)?;
            }
        }
        let per_iteration = kind == "for" && mutable && !names.is_empty();
        let size = 96 + 80 * names.len();
        if per_iteration {
            // Closures created by the initializer keep the initial scope.
            self.charge(at, 1, size)?;
            if !env.is_unique() {
                env = env.duplicate();
            }
        }
        let mut iter = if kind == "of" {
            let expr = cond
                .as_ref()
                .ok_or_else(|| Error::new(at, "E_PARSE", "Missing for...of source"))?;
            let values = self.eval(expr, &env)?;
            Some(self.iterable(&values, at)?)
        } else {
            None
        };
        let mut index = 0;
        loop {
            self.charge(at, 1, 0)?;
            if let Some(iterator) = &mut iter {
                let Some(value) = iterator.next(self, at)? else {
                    break;
                };
                let pattern = item_pattern
                    .ok_or_else(|| Error::new(at, "E_PARSE", "Missing for...of binding"))?;
                self.charge(at, 1, size)?;
                env = Env::new(Some(parent.clone()));
                for name in &names {
                    env.define(name, Value::Unset, mutable);
                }
                self.init(pattern, value, &env)?;
            } else if kind != "do" {
                if let Some(test) = cond {
                    if !self.eval(test, &env)?.truth() {
                        break;
                    }
                }
            }

            // A visual iteration commits only after its update and do-while
            // test succeed. Return and break commit without either operation.
            let bindings = visual.then(|| env.bindings(false));
            let mut step = |vm: &mut Self| -> Result<Flow> {
                let flow = vm.execute(body, &env, visual)?;
                if matches!(flow, Flow::Break | Flow::Return(_)) {
                    return Ok(flow);
                }
                if per_iteration {
                    vm.charge(at, 1, size)?;
                    if !env.is_unique() {
                        env = env.duplicate();
                    }
                }
                for expr in update {
                    vm.eval(expr, &env)?;
                }
                if kind == "do" {
                    if let Some(test) = cond {
                        if !vm.eval(test, &env)?.truth() {
                            return Ok(Flow::Break);
                        }
                    }
                }
                Ok(Flow::Next)
            };
            let control = if let Some(args) = bindings {
                let flow = self.iteration(args, at, index, step)?;
                index += 1;
                flow
            } else {
                step(self)?
            };
            match control {
                Flow::Break => break,
                Flow::Return(_) => return Ok(control),
                Flow::Next | Flow::Continue => {}
            }
        }
        Ok(Flow::Next)
    }
}
