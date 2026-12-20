//! Mutable language objects share identity. Closures capture lexical cells.
use crate::{
    syntax::{Body, Expr},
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
pub enum Value {
    #[default]
    Undefined,
    Unset,
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Units(Rc<Vec<u16>>),
    Array(Rc<RefCell<Vec<Value>>>),
    Object(Rc<RefCell<IndexMap<String, Value>>>),
    Function(Rc<Closure>),
    Native(String),
    Bytes(Rc<Vec<u8>>),
    Collection(Rc<RefCell<crate::builtins::Collection>>),
    Cursor(Rc<RefCell<crate::builtins::Cursor>>),
    Typed(Rc<crate::builtins::TypedArray>),
    Matrix(Rc<crate::builtins::Matrix>),
    Path2D(Rc<crate::model::PathData>),
    Curve(Rc<crate::model::Curve>),
    Wave(Rc<crate::audio::Wave>),
}
impl Value {
    pub(crate) fn may_retain(&self) -> bool {
        matches!(
            self,
            Self::Function(_)
                | Self::Wave(_)
                | Self::Array(_)
                | Self::Object(_)
                | Self::Collection(_)
                | Self::Cursor(_)
        )
    }
    pub fn array(items: Vec<Value>) -> Self {
        Self::Array(Rc::new(RefCell::new(items)))
    }
    pub fn object(items: IndexMap<String, Value>) -> Self {
        Self::Object(Rc::new(RefCell::new(items)))
    }
    pub fn as_num(&self) -> Option<f64> {
        match self {
            Self::Num(n) => Some(*n),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn items(&self) -> Option<Vec<Self>> {
        match self {
            Self::Array(a) => Some(a.borrow().clone()),
            Self::Typed(a) => Some(a.values()),
            _ => None,
        }
    }
    pub fn field(&self, k: &str) -> Self {
        match self {
            Self::Object(o) => o.borrow().get(k).cloned().unwrap_or_default(),
            _ => Self::Undefined,
        }
    }
    pub fn callable(&self) -> bool {
        match self {
            Self::Function(f) => !f.is_macro,
            Self::Native(n) => !matches!(
                n.as_str(),
                "Object" | "Map" | "Set" | "Array" | "Math" | "JSON" | "camera" | "Path2D"
            ),
            Self::Wave(_) => true,
            _ => false,
        }
    }
    pub fn scalar(&self) -> Option<serde_json::Value> {
        match self {
            Self::Str(s) => Some(s.clone().into()),
            Self::Bool(b) => Some((*b).into()),
            Self::Null => Some(serde_json::Value::Null),
            Self::Num(n) if n.is_finite() => Some((*n).into()),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Closure {
    pub name: String,
    pub params: Vec<Expr>,
    pub body: Body,
    pub env: Env,
    pub is_macro: bool,
    pub at: usize,
    pub file: usize,
}
#[derive(Clone)]
struct Cell {
    domain: Option<Rc<crate::syntax::Domain>>,
    value: Value,
    mutable: bool,
}
type Bindings = RefCell<IndexMap<String, Cell>>;
// New objects cannot point back to themselves until a write publishes a
// reference. Track just those destinations and captured lexical frames. A
// weak entry permits ordinary acyclic values to die during execution.
trait Links {
    fn disconnect(&self);
}
impl<T: Default> Links for RefCell<T> {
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
                value,
                mutable,
                domain: None,
            },
        );
    }
    pub(crate) fn annotate(&self, name: &str, domain: Rc<crate::syntax::Domain>) {
        if let Some(cell) = self.cells.borrow_mut().get_mut(name) {
            cell.domain = Some(domain);
        }
    }
    fn resolve(&self, name: &str) -> Option<&Self> {
        let mut current = Some(self);
        while let Some(e) = current {
            if e.cells.borrow().contains_key(name) {
                return Some(e);
            }
            current = e.parent.as_deref();
        }
        None
    }
    pub(crate) fn lookup(&self, name: &str) -> Option<(usize, Value, bool)> {
        let env = self.resolve(name)?;
        let cells = env.cells.borrow();
        let c = &cells[name];
        Some((Rc::as_ptr(&env.cells) as usize, c.value.clone(), c.mutable))
    }
    pub fn immutable(&self, name: &str) -> Option<Value> {
        let scope = self.resolve(name)?;
        crate::incremental::observe(Rc::as_ptr(&scope.cells) as usize, name);
        let cells = scope.cells.borrow();
        let c = &cells[name];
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
        let msg = if matches!(name, "mdct" | "noise") {
            format!("Import {name} first with import {{{name}}} from \"std:audio\";")
        } else {
            format!("Undefined name {name}")
        };
        Error::new(at, code, msg)
    }
    pub fn get(&self, name: &str, at: usize) -> Result<Value> {
        let scope = self.resolve(name).ok_or_else(|| Self::missing(name, at))?;
        crate::incremental::observe(Rc::as_ptr(&scope.cells) as usize, name);
        let cells = scope.cells.borrow();
        let v = &cells[name].value;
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
        let scope = self.resolve(name).ok_or_else(|| Self::missing(name, at))?;
        crate::incremental::observe(Rc::as_ptr(&scope.cells) as usize, name);
        let mut cells = scope.cells.borrow_mut();
        let c = &mut cells[name];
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
