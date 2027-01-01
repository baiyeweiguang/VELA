//! Lexical declaration instantiation and statement control flow.
use crate::ir::{Block, Body, LoopKind, Stmt, StmtKind as S};
use crate::{Closure, Env, Error, Execution, Flow, Result, Value};
use std::rc::Rc;

impl Execution {
    fn declaration(&mut self, stmt: &Stmt, env: &Env) -> Result<Value> {
        let S::Function {
            name,
            params,
            body,
            is_macro,
            external,
        } = &stmt.kind
        else {
            unreachable!()
        };
        let value = Value::Function(Rc::new(Closure {
            name: name.clone(),
            params: params.clone(),
            body: Body::Block(body.clone()),
            env: env.clone(),
            is_macro: *is_macro,
            external: if *external {
                Some(
                    self.binding
                        .facts
                        .externs
                        .binary_search_by_key(&(self.file, stmt.at), |d| (d.file, d.at))
                        .map_err(|_| {
                            Error::new(stmt.at, "E_BINDING", "Missing extern declaration")
                        })?,
                )
            } else {
                None
            },
            fragment_factory: !is_macro && body.fragment_factory(),
            at: stmt.at,
            file: self.file,
        }));
        self.observe_object(&value, stmt.at)?;
        Ok(value)
    }

    pub(crate) fn scope(&mut self, block: &Block, parent: &Env) -> Result<Env> {
        let env = Env::new(Some(parent.clone()));
        let mut count = 0;
        for &index in &block.declarations {
            let stmt = &block.code[index];
            match &stmt.kind {
                S::Function { name, is_macro, .. } => {
                    let value = if *is_macro {
                        Value::Unset
                    } else {
                        self.declaration(stmt, &env)?
                    };
                    env.define(name, value, false);
                    count += 1;
                }
                S::Declare { mutable, .. } => {
                    for name in &stmt.names {
                        env.define(name, Value::Unset, *mutable);
                        count += 1;
                    }
                }
                _ => unreachable!("only declarations belong to the scope index"),
            }
        }
        self.budget
            .charge(block.code.first().map_or(0, |s| s.at), 1, 96 + 96 * count)?;
        Ok(env)
    }

    pub(crate) fn execute(&mut self, block: &Block, parent: &Env, visual: bool) -> Result<Flow> {
        stacker::maybe_grow(128 * 1024, 2 * 1024 * 1024, || {
            let env = self.scope(block, parent)?;
            self.run_block(block, &env, visual)
        })
    }

    pub(crate) fn run_block(&mut self, block: &Block, env: &Env, visual: bool) -> Result<Flow> {
        let run = |vm: &mut Self| {
            #[cfg(feature = "scene")]
            if let Some(regions) = vm
                .binding
                .regions
                .as_ref()
                .filter(|p| visual && vm.file == 0 && p.owns(block))
            {
                return regions.clone().execute(vm, env);
            }
            vm.run_statements(&block.code, env, visual)
        };
        run(self).map_err(|mut error| {
            self.capture(&mut error, env);
            error
        })
    }

    pub(crate) fn run_statements(
        &mut self,
        code: &[Stmt],
        env: &Env,
        visual: bool,
    ) -> Result<Flow> {
        for stmt in code {
            // A cached visual subtree cannot replay collected values.
            let flow = if visual && self.collecting.is_some() {
                self.statement_uncached(stmt, env, visual)?
            } else {
                self.statement(stmt, env, visual)?
            };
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
        self.budget.charge(at, 1, 0)?;
        let kind = match &stmt.kind {
            S::Function {
                is_macro: false, ..
            } => return Ok(Flow::Next),
            S::Function { name, .. } => {
                self.document.macro_ns.insert(
                    (self.file, at),
                    self.document.namespaces.last().cloned().unwrap_or_default(),
                );
                env.set(name, self.declaration(stmt, env)?, at, true)?;
                "macro"
            }
            S::Declare { mutable, bindings } => {
                if bindings.len() > 1 {
                    self.budget.charge(at, bindings.len() - 1, 0)?;
                }
                for (pattern, init) in bindings {
                    let value = init
                        .as_ref()
                        .map(|node| self.eval(node, env))
                        .transpose()?
                        .unwrap_or_default();
                    self.init(pattern, value, env)?;
                    if !self.observation.inspecting && self.binding.facts.inspection {
                        if let Some(expr) = init {
                            if self.binding.deps(self.file, expr.at).dynamic() {
                                self.budget.charge(expr.at, 0, 96)?;
                                env.bind_recipe(pattern, self.file, expr);
                            }
                        }
                    }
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
                let take = self.eval(cond, env)?.truth();
                let branch = if take { Some(yes) } else { no.as_ref() };
                if let Some(body) = branch {
                    let flow =
                        self.choice(cond.at, take as u64, |vm| vm.execute(body, env, visual))?;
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
                let flow = self.choice(at, start as u64, |vm| {
                    vm.run_statements(&body.code[start..], &local, visual)
                })?;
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
        let mut names: &[String] = &[];
        let mut mutable = false;
        let mut item_pattern = None;
        if let Some(initial) = init {
            if let S::Declare {
                mutable: writable,
                bindings,
            } = &initial.kind
            {
                names = &initial.names;
                mutable = *writable;
                item_pattern = bindings.first().map(|(pattern, _)| pattern);
                for name in names {
                    env.define(name, Value::Unset, mutable);
                }
            }
            if *kind != LoopKind::ForOf {
                self.statement(initial, &env, visual)?;
            }
        }
        let per_iteration = *kind == LoopKind::For && mutable && !names.is_empty();
        let size = 96 + 80 * names.len();
        if per_iteration {
            // Closures created by the initializer keep the initial scope.
            self.budget.charge(at, 1, size)?;
            if !env.is_unique() {
                env = env.duplicate();
            }
        }
        let mut iter = if *kind == LoopKind::ForOf {
            let expr = cond
                .as_ref()
                .ok_or_else(|| Error::new(at, "E_PARSE", "Missing for...of source"))?;
            let values = self.eval(expr, &env)?;
            Some(self.iterable(&values, at)?)
        } else {
            None
        };
        let mut numeric = (per_iteration && self.collecting.is_none())
            .then(|| self.numeric_loop(stmt, &env, visual))
            .flatten();
        let before = (self.budget.steps, self.budget.allocated);
        let mut index = 0;
        loop {
            self.budget.charge(at, 1, 0)?;
            if let Some(iterator) = &mut iter {
                let Some(value) = iterator.next(self, at)? else {
                    break;
                };
                let pattern = item_pattern
                    .ok_or_else(|| Error::new(at, "E_PARSE", "Missing for...of binding"))?;
                self.budget.charge(at, 1, size)?;
                env = Env::new(Some(parent.clone()));
                for name in names {
                    env.define(name, Value::Unset, mutable);
                }
                self.init(pattern, value, &env)?;
            } else if *kind != LoopKind::Do {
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
                    vm.budget.charge(at, 1, size)?;
                    if !env.is_unique() {
                        env = env.duplicate();
                    }
                }
                for expr in update {
                    vm.eval(expr, &env)?;
                }
                if *kind == LoopKind::Do {
                    if let Some(test) = cond {
                        if !vm.eval(test, &env)?.truth() {
                            return Ok(Flow::Break);
                        }
                    }
                }
                Ok(Flow::Next)
            };
            let control = self.choice(at, index as u64, |vm| {
                if let Some(args) = bindings {
                    vm.iteration(args, at, index, step)
                } else {
                    step(vm)
                }
            })?;
            index += 1;
            match control {
                Flow::Break => break,
                Flow::Return(_) => return Ok(control),
                Flow::Next | Flow::Continue => {}
            }
            if let Some(mut plan) = numeric.take() {
                // Always evaluate the final (false) condition normally.
                plan.finish(self, &env, stmt, visual, before)?;
            }
        }
        Ok(Flow::Next)
    }
}
