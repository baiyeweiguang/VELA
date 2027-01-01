//! Mutable language objects share identity. Closures capture lexical cells.
use crate::{
    ir::{Body, Expr, List},
    Error, Result,
};
use indexmap::IndexMap;
use std::collections::HashMap;
use std::{
    cell::RefCell,
    fmt,
    rc::{Rc, Weak},
};

#[derive(Clone, Debug, Default)]
pub struct Runtime;
impl vela_stdlib::value::Types for Runtime {
    type Closure = Closure;
    type Fragment = super::fragment::Fragment;
    type Collection = crate::builtins::Collection;
    type Cursor = crate::builtins::Cursor;
    type Matrix = crate::builtins::Matrix;
    type Path = crate::model::PathData;
    fn is_macro(f: &Closure) -> bool {
        f.is_macro
    }
    fn is_map(c: &Self::Collection) -> bool {
        c.is_map
    }
    fn matrix(values: Vec<f64>, at: usize) -> Result<Self::Matrix> {
        Self::Matrix::new(values, at)
    }
    fn elements(m: &Self::Matrix) -> &[f64] {
        &m.values
    }
}
pub type Value = vela_stdlib::value::Value<Runtime>;
#[derive(Clone, Debug)]
pub struct Closure {
    pub name: String,
    pub params: List<Expr>,
    pub body: Body,
    pub env: Env,
    pub is_macro: bool,
    pub(crate) fragment_factory: bool,
    pub(crate) external: Option<usize>,
    pub at: usize,
    pub file: usize,
}
#[derive(Clone)]
struct Cell {
    recipe: Option<Rc<(usize, Expr, Expr)>>,
    written: bool,
    domain: Option<Rc<crate::frontend::Domain>>,
    origin: Option<(usize, usize)>,
    value: Value,
    mutable: bool,
}
pub(super) fn pattern_names(pattern: &Expr) -> Vec<&str> {
    use crate::ir::ExprKind as E;
    let mut stack = vec![pattern];
    let mut names = Vec::new();
    while let Some(p) = stack.pop() {
        match &p.kind {
            E::Id(n) => names.push(n.as_str()),
            E::Rest(t) | E::Default(t, _) => stack.push(t),
            E::ArrayPattern(items) => stack.extend(items.iter().flatten()),
            E::ObjectPattern(items) => stack.extend(items.iter().map(|(_, p)| p)),
            _ => {}
        }
    }
    names
}
type Bindings = RefCell<IndexMap<String, Cell>>;
// New objects cannot point back to themselves until a write publishes a
// reference. Track just those destinations and captured lexical frames. A
// weak entry permits ordinary acyclic values to die during execution.
trait Links {
    fn erased(self: Rc<Self>) -> Rc<dyn std::any::Any>
    where
        Self: 'static;
    fn disconnect(&self);
}
impl<T: Default> Links for RefCell<T> {
    fn erased(self: Rc<Self>) -> Rc<dyn std::any::Any>
    where
        Self: 'static,
    {
        self
    }
    fn disconnect(&self) {
        if let Ok(mut links) = self.try_borrow_mut() {
            *links = T::default();
        }
    }
}

#[derive(Default)]
struct Registry {
    pending: HashMap<usize, Weak<dyn Links>>,
    sweep_at: usize,
    schedule: cycles::Schedule,
}
impl Registry {
    fn record<T: Default + 'static>(&mut self, cells: &Rc<RefCell<T>>) {
        if self.pending.len() >= self.sweep_at.max(1024) {
            self.pending.retain(|_, slot| slot.strong_count() > 0);
            // Leave enough headroom even when nearly every slot survived.
            self.sweep_at = self.pending.len().saturating_mul(2).max(1024);
        }
        self.pending
            .entry(Rc::as_ptr(cells) as usize)
            .or_insert_with(|| Rc::downgrade(cells) as Weak<dyn Links>);
    }
}

#[derive(Clone)]
pub struct Env {
    cells: Rc<Bindings>,
    parent: Option<Rc<Env>>,
    captured: Rc<RefCell<Registry>>,
}
impl fmt::Debug for Env {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Env")
            .field("names", &self.cells.borrow().keys())
            .finish()
    }
}
impl Env {
    pub fn new(parent: Option<Self>) -> Self {
        let captured = parent
            .as_ref()
            .map(|p| p.captured.clone())
            .unwrap_or_default();
        Self {
            cells: Default::default(),
            parent: parent.map(Rc::new),
            captured,
        }
    }
    pub(crate) fn reserve(&self, extra: usize) {
        self.cells.borrow_mut().reserve(extra);
    }
    pub fn is_unique(&self) -> bool {
        Rc::strong_count(&self.cells) == 1
    }
    pub fn duplicate(&self) -> Self {
        Self {
            cells: Rc::new(RefCell::new(self.cells.borrow().clone())),
            ..self.clone()
        }
    }
    fn remember(&self, v: &Value, from_child: bool) {
        // A direct write to fresh argument cells cannot form a back edge.
        // For ancestor writes a single Rc<Env> may itself have many owners,
        // so the cells' reference count alone cannot rule out a cycle.
        if v.may_retain() && (from_child || !self.is_unique()) {
            self.captured.borrow_mut().record(&self.cells);
        }
    }

    pub(crate) fn record_container(&self, receiver: &Value) {
        let mut registry = self.captured.borrow_mut();
        match receiver {
            Value::Array(a) => registry.record(a),
            Value::Object(o) => registry.record(o),
            Value::Collection(c) => registry.record(c),
            _ => {}
        }
    }

    pub(crate) fn release(&self) {
        // Hold live destinations until every link has been disconnected.
        // Otherwise releasing one long ring could recurse through all nodes.
        let live = self
            .captured
            .take()
            .pending
            .into_values()
            .filter_map(|entry| entry.upgrade())
            .collect::<Vec<_>>();
        for slot in &live {
            slot.disconnect();
        }
    }
    pub fn define(&self, name: &str, value: Value, mutable: bool) {
        self.remember(&value, false);
        self.cells.borrow_mut().insert(
            name.into(),
            Cell {
                recipe: None,
                written: false,
                value,
                mutable,
                domain: None,
                origin: None,
            },
        );
    }
    pub(super) fn bind_recipe(&self, pattern: &Expr, file: usize, expr: &Expr) {
        let recipe = Rc::new((file, expr.clone(), pattern.clone()));
        let mut cells = self.cells.borrow_mut();
        for name in pattern_names(pattern) {
            if let Some(cell) = cells.get_mut(name) {
                cell.recipe = Some(recipe.clone());
            }
        }
    }
    pub(super) fn written(&self, name: &str) -> bool {
        self.resolve(name)
            .is_some_and(|(e, i)| e.cells.borrow()[i].written)
    }
    pub(super) fn input_binding(&self, name: &str) -> bool {
        self.resolve(name)
            .is_some_and(|(env, _)| env.parent.is_none())
    }
    pub(super) fn recipe(&self, name: &str) -> Option<(Env, Rc<(usize, Expr, Expr)>)> {
        let (owner, i) = self.resolve(name)?;
        let recipe = owner.cells.borrow()[i].recipe.clone()?;
        Some((owner.clone(), recipe))
    }
    pub(crate) fn set_origin(&self, name: &str, site: (usize, usize)) {
        if let Some(cell) = self.cells.borrow_mut().get_mut(name) {
            cell.origin = Some(site);
        }
    }
    pub(crate) fn origin(&self, name: &str) -> Option<(usize, usize)> {
        let (owner, i) = self.resolve(name)?;
        owner.cells.borrow()[i].origin
    }
    pub(crate) fn arguments(&self) -> serde_json::Map<String, serde_json::Value> {
        let mut scope = Some(self);
        while let Some(env) = scope {
            if env.cells.borrow().values().any(|c| c.origin.is_some()) {
                return env.bindings(false);
            }
            scope = env.parent.as_deref();
        }
        Default::default()
    }
    pub(crate) fn annotate(&self, name: &str, domain: Rc<crate::frontend::Domain>) {
        if let Some(cell) = self.cells.borrow_mut().get_mut(name) {
            cell.domain = Some(domain);
        }
    }
    // Consume the index immediately, before running any user code. This
    // avoids hashing a captured name again after finding its owning scope.
    fn resolve(&self, name: &str) -> Option<(&Self, usize)> {
        let mut current = Some(self);
        while let Some(e) = current {
            if let Some(index) = e.cells.borrow().get_index_of(name) {
                return Some((e, index));
            }
            current = e.parent.as_deref();
        }
        None
    }
    pub(crate) fn lookup(&self, name: &str) -> Option<(usize, Value, bool)> {
        let (env, i) = self.resolve(name)?;
        let cells = env.cells.borrow();
        let c = &cells[i];
        Some((Rc::as_ptr(&env.cells) as usize, c.value.clone(), c.mutable))
    }
    pub fn immutable(&self, name: &str) -> Option<Value> {
        let (scope, i) = self.resolve(name)?;
        crate::cache::observe(Rc::as_ptr(&scope.cells) as usize, name);
        let cells = scope.cells.borrow();
        let c = &cells[i];
        if c.mutable || matches!(c.value, Value::Unset) {
            None
        } else {
            Some(c.value.clone())
        }
    }
    pub fn has(&self, name: &str) -> bool {
        self.resolve(name).is_some()
    }
    fn missing(name: &str, at: usize) -> Error {
        let code = if matches!(name, "Date" | "eval" | "Function" | "Promise") {
            "E_UNSUPPORTED"
        } else {
            "E_NAME"
        };
        let msg = vela_stdlib::missing(name);
        Error::new(at, code, msg)
    }
    pub fn get(&self, name: &str, at: usize) -> Result<Value> {
        let (scope, i) = self.resolve(name).ok_or_else(|| Self::missing(name, at))?;
        crate::cache::observe(Rc::as_ptr(&scope.cells) as usize, name);
        let cells = scope.cells.borrow();
        let v = &cells[i].value;
        if matches!(v, Value::Unset) {
            return Err(Error::new(
                at,
                "E_UNINITIALIZED",
                format!("{name} has not been initialized"),
            ));
        }
        Ok(v.clone())
    }
    pub fn set(&self, name: &str, v: Value, at: usize, initialize: bool) -> Result<()> {
        let (scope, i) = self.resolve(name).ok_or_else(|| Self::missing(name, at))?;
        crate::cache::observe(Rc::as_ptr(&scope.cells) as usize, name);
        let mut cells = scope.cells.borrow_mut();
        let c = &mut cells[i];
        if !initialize {
            if matches!(c.value, Value::Unset) {
                return Err(Error::new(
                    at,
                    "E_UNINITIALIZED",
                    format!("{name} has not been initialized"),
                ));
            }
            if !c.mutable {
                return Err(Error::new(
                    at,
                    "E_TYPE",
                    "Cannot reassign a const, function, macro or built-in binding",
                ));
            }
        }
        if let Some(domain) = &c.domain {
            domain.validate(&v, at, name)?;
        }
        scope.remember(&v, !std::ptr::eq(self, scope));
        if !initialize {
            c.written = true;
            c.origin = None;
        }
        c.value = v;
        Ok(())
    }
    pub(crate) fn bindings(&self, outer: bool) -> serde_json::Map<String, serde_json::Value> {
        let mut out = serde_json::Map::new();
        let mut scope = Some(self);
        while let Some(env) = scope {
            if env.parent.is_none() {
                break;
            }
            for (k, c) in env
                .cells
                .borrow()
                .iter()
                .take(if outer { usize::MAX } else { 16 })
            {
                if k.chars().count() > 80
                    || matches!(&c.value,Value::Str(s) if s.chars().count()>96||s.chars().any(char::is_control))
                {
                    continue;
                }
                if (outer && !matches!(c.value, Value::Num(_))) || (outer && out.len() >= 12) {
                    continue;
                }
                if let Some(v) = c.value.scalar() {
                    out.entry(k).or_insert(v);
                } else if outer {
                    if let Value::Num(n) = c.value {
                        out.entry(k)
                            .or_insert_with(|| crate::builtins::decimal(n).into());
                    }
                }
            }
            if !outer || out.len() >= 12 {
                break;
            }
            scope = env.parent.as_deref();
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transient_containers_do_not_accumulate_weak_entries_or_keep_contents_alive() {
        let env = Env::new(None);
        let Value::Array(probe) = Value::array(vec![]) else {
            unreachable!()
        };
        for _ in 0..50_000 {
            let temporary = Value::array(vec![Value::Array(probe.clone())]);
            env.record_container(&temporary);
        }
        assert_eq!(Rc::strong_count(&probe), 1);
        assert!(env.captured.borrow().pending.len() <= 1024);
        env.release();
        assert!(env.captured.borrow().pending.is_empty());
    }
}

mod cycles;
