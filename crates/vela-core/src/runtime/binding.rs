//! Destructuring is deliberately interleaved with iteration. A computed
//! assignment target can consume the very iterator being destructured.
use super::{nullish, Reference};
use crate::ir::{Expr, ExprKind as E};
use crate::{Env, Error, Execution, Result, Value};
use indexmap::IndexMap;
use std::collections::HashSet;

impl Execution {
    fn binding_target(
        &mut self,
        item: &Expr,
        env: &Env,
        assign: bool,
    ) -> Result<Option<Reference>> {
        if assign {
            let target = match &item.kind {
                E::Default(target, _) | E::Rest(target) => target.as_ref(),
                _ => item,
            };
            if matches!(target.kind, E::Id(_) | E::Get(..)) {
                return Ok(Some(self.target(target, env)?));
            }
        }
        Ok(None)
    }

    pub(super) fn init(&mut self, pattern: &Expr, value: Value, env: &Env) -> Result<()> {
        self.bind(pattern, value, env, false, None)
    }

    pub(super) fn bind(
        &mut self,
        pattern: &Expr,
        value: Value,
        env: &Env,
        assign: bool,
        reference: Option<Reference>,
    ) -> Result<()> {
        let at = pattern.at;
        if let Some(reference) = reference {
            if !matches!(pattern.kind, E::Default(..)) {
                reference.write(self, value, at)?;
                return Ok(());
            }
            self.budget.charge(at, 1, 0)?;
            if let E::Default(target, default) = &pattern.kind {
                let value = if matches!(value, Value::Undefined) {
                    self.eval(default, env)?
                } else {
                    value
                };
                reference.write(self, value, target.at)?;
            }
            return Ok(());
        }
        if let E::Id(name) = &pattern.kind {
            if !assign && !self.verification.types.is_empty() {
                if let Some(d) = self.verification.types.get(&(self.file, at)) {
                    env.annotate(name, d.clone());
                }
            }
            return env.set(name, value, at, !assign);
        }
        self.budget.charge(at, 1, 0)?;
        match &pattern.kind {
            E::Default(target, default) => {
                let value = if matches!(value, Value::Undefined) {
                    self.eval(default, env)?
                } else {
                    value
                };
                self.bind(target, value, env, assign, None)?;
            }
            E::ArrayPattern(items) => {
                let mut iter = self.iterable(&value, at)?;
                for item in items {
                    let Some(item) = item else {
                        self.budget.charge(at, 1, 0)?;
                        iter.next(self, at)?;
                        continue;
                    };
                    let target = self.binding_target(item, env, assign)?;
                    if let E::Rest(rest) = &item.kind {
                        let mut out = Vec::new();
                        while let Some(value) = iter.next(self, at)? {
                            self.budget.capacity(out.len() + 1, item.at, 1)?;
                            out.push(value);
                        }
                        self.bind(rest, Value::array(out), env, assign, target)?;
                    } else {
                        let v = iter.next(self, at)?.unwrap_or_default();
                        self.bind(item, v, env, assign, target)?;
                    }
                }
            }
            E::ObjectPattern(fields) => {
                if nullish(&value) {
                    return Err(Error::new(
                        at,
                        "E_TYPE",
                        "Cannot destructure null or undefined",
                    ));
                }
                let mut used = HashSet::new();
                for (key, item) in fields {
                    if let E::Rest(rest) = &item.kind {
                        let target = self.binding_target(item, env, assign)?;
                        let mut out = IndexMap::new();
                        for (k, v) in self.own_items(&value, item.at)? {
                            if !used.contains(&k) {
                                self.budget.capacity(out.len() + 1, item.at, 1)?;
                                out.insert(k, v);
                            }
                        }
                        self.bind(rest, Value::object(out), env, assign, target)?;
                    } else {
                        let key = key.as_ref().ok_or_else(|| {
                            Error::new(item.at, "E_PARSE", "Invalid destructuring target")
                        })?;
                        let name = self.field_key(key, env)?;
                        let target = self.binding_target(item, env, assign)?;
                        let v = self.get(&value, &name, item.at)?;
                        used.insert(name);
                        self.bind(item, v, env, assign, target)?;
                    }
                }
            }
            _ => return Err(Error::new(at, "E_PARSE", "Invalid destructuring target")),
        }
        Ok(())
    }
}
