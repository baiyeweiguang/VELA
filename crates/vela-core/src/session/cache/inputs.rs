//! Stable identities are ordinals in a traversal, never process addresses.
//! In addition to the input digest, hold the live references until execution
//! finishes so replacing an object by an equal object is detected as a write.
use super::*;
use indexmap::{IndexMap, IndexSet};
use serde::{Deserialize, Serialize};
use std::{cell::RefCell, rc::Rc};

#[derive(Default)]
pub(super) struct Code {
    pub hash: String,
    pub independent_samples: bool,
    pub names: IndexSet<String>,
    pub offsets: Vec<usize>,
}
impl Code {
    pub fn instructions(s: &impl Serialize) -> Option<Self> {
        let mut tree = serde_json::to_value(s).ok()?;
        let mut code = Self::default();
        code.walk(&mut tree, 0)?;
        code.hash = store::fingerprint(&tree);
        Some(code)
    }
    fn walk(&mut self, v: &mut Json, depth: usize) -> Option<()> {
        if depth > 96 {
            return None;
        }
        match v {
            Json::Object(o) => {
                if o.contains_key("at") {
                    o.remove("byte");
                }
                if let Some(at) = o.get_mut("at") {
                    self.offsets.push(at.as_u64()? as usize);
                    *at = 0.into();
                }
                if let Some(named) = o.get_mut("Named") {
                    self.offsets.push(named[1].as_u64()? as usize);
                    named[1] = 0.into();
                }
                if let Some(id) = o.get("Id").or_else(|| o.get("New").map(|v| &v[0])) {
                    self.names.insert(id.as_str()?.into());
                }
                // Short element calls are lexical reads just like expr calls.
                // Keep aliases and transitive module captures in the key.
                if let Some(tag) = o.get("Element") {
                    let name = tag[0].as_str()?;
                    if vela_stdlib::binding::sink(name).is_some() {
                        return None;
                    }
                    {
                        self.names
                            .insert(name.split_once('.').map_or(name, |(root, _)| root).into());
                    }
                }
                if let Some(setting) = o.get("Setting") {
                    if setting[0]
                        .as_str()
                        .and_then(vela_stdlib::binding::Directive::parse)
                        .is_some_and(|d| d.event())
                    {
                        return None;
                    }
                }
                for x in o.values_mut() {
                    self.walk(x, depth + 1)?;
                }
            }
            Json::Array(a) => {
                for x in a {
                    self.walk(x, depth + 1)?;
                }
            }
            _ => {}
        }
        Some(())
    }
}

#[derive(Debug, Hash, PartialEq, Eq)]
enum Key {
    Cell(usize, String),
    Object(usize),
}
#[derive(Clone)]
enum Target {
    Cell(Env, String, Value),
    Empty(Rc<RefCell<Vec<Value>>>),
}

pub(super) struct Snapshot {
    hash: Sha256,
    pub offsets: Vec<nodes::Position>,
    refs: IndexMap<Key, Option<Target>>,
    live: Vec<Value>,
    elems: usize,
}

fn scalar(v: &Value) -> bool {
    matches!(
        v,
        Value::Bool(_)
            | Value::Num(_)
            | Value::Str(_)
            | Value::Null
            | Value::Undefined
            | Value::Units(_)
    )
}

struct Visitor<'a> {
    vm: &'a Execution,
    result: Snapshot,
    skip: Option<&'a Snapshot>,
    pcm: bool,
    can_write: bool,
}

impl Visitor<'_> {
    fn bytes(&mut self, bytes: &[u8]) {
        self.result.hash.update(bytes.len().to_le_bytes());
        self.result.hash.update(bytes);
    }
    fn tag(&mut self, tag: u8) {
        self.result.hash.update([tag]);
    }
    fn index(&mut self, i: usize) {
        self.result.hash.update(i.to_le_bytes());
    }
    fn seen(&mut self, key: Key, target: Option<Target>) -> bool {
        if let Some(i) = self.result.refs.get_index_of(&key) {
            self.tag(0);
            self.index(i);
            true
        } else {
            self.tag(1);
            self.result.refs.insert(key, target);
            false
        }
    }
    fn cell(&mut self, env: &Env, name: &str, read: bool, depth: usize) -> Option<()> {
        self.bytes(name.as_bytes());
        let Some((ptr, value, mutable)) = env.lookup(name) else {
            self.tag(0);
            return Some(());
        };
        self.tag(1);
        self.tag(mutable as u8);
        let key = Key::Cell(ptr, name.into());
        let value = match self.skip.and_then(|s| s.refs.get(&key)) {
            Some(Some(Target::Cell(_, _, old))) => old.clone(),
            _ => value,
        };
        if !read && scalar(&value) {
            self.tag(0);
            return Some(());
        }
        self.tag(1);
        let target = (self.can_write && mutable && scalar(&value))
            .then(|| Target::Cell(env.clone(), name.into(), value.clone()));
        if !self.seen(key, target) {
            self.value(&value, depth + 1)?;
        }
        Some(())
    }
    fn value(&mut self, v: &Value, depth: usize) -> Option<()> {
        self.result.elems += 1;
        if depth > 48 || self.result.elems > 1_000_000 {
            return None;
        }
        match v {
            Value::Undefined => self.tag(0),
            Value::Null => self.tag(1),
            Value::Unset => self.tag(2),
            Value::Bool(b) => {
                self.tag(3);
                self.tag(*b as u8);
            }
            Value::Num(n) => {
                self.tag(4);
                self.result.hash.update(n.to_bits().to_le_bytes());
            }
            Value::Str(s) => {
                self.tag(5);
                self.bytes(s.as_bytes());
            }
            Value::Units(s) => {
                self.tag(6);
                self.index(s.len());
                for u in s.iter() {
                    self.result.hash.update(u.to_le_bytes());
                }
            }
            Value::Native(n) => {
                if !vela_stdlib::binding::replayable(n) {
                    return None;
                }
                self.tag(7);
                self.bytes(n.as_bytes());
                if matches!(n.as_str(), vela_stdlib::binding::INPUT) {
                    self.value(&self.vm.library_input, depth + 1)?;
                }
            }
            Value::Array(a) => {
                self.tag(8);
                let frozen = self.vm.is_frozen(v);
                self.tag(u8::from(frozen));
                let key = Key::Object(Rc::as_ptr(a) as usize);
                let contents = a.try_borrow().ok()?;
                let skip = matches!(
                    self.skip.and_then(|s| s.refs.get(&key)),
                    Some(Some(Target::Empty(_)))
                );
                let target = (self.can_write && !frozen && contents.is_empty())
                    .then(|| Target::Empty(a.clone()));
                if !self.seen(key, target) {
                    self.result.live.push(v.clone());
                    if skip {
                        self.index(0)
                    } else {
                        self.index(contents.len());
                        for x in contents.iter() {
                            self.value(x, depth + 1)?;
                        }
                    }
                }
            }
            Value::Object(o) => {
                self.tag(9);
                self.tag(u8::from(self.vm.is_frozen(v)));
                if !self.seen(Key::Object(Rc::as_ptr(o) as usize), None) {
                    self.result.live.push(v.clone());
                    let contents = o.try_borrow().ok()?;
                    self.index(contents.len());
                    for (k, x) in contents.iter() {
                        self.bytes(k.as_bytes());
                        self.value(x, depth + 1)?;
                    }
                }
            }
            Value::Function(f) => {
                self.tag(10);
                if !self.seen(Key::Object(Rc::as_ptr(f) as usize), None) {
                    self.result.live.push(v.clone());
                    let code = Code::instructions(&(&f.params, &f.body))?;
                    self.result.offsets.push((f.file, f.at));
                    self.result
                        .offsets
                        .extend(code.offsets.into_iter().map(|at| (f.file, at)));
                    self.index(f.file);
                    self.tag(f.is_macro as u8);
                    self.bytes(f.name.as_bytes());
                    self.bytes(code.hash.as_bytes());
                    if f.is_macro {
                        self.bytes(
                            store::fingerprint(&self.vm.document.macro_ns.get(&(f.file, f.at)))
                                .as_bytes(),
                        );
                    }
                    for name in code.names {
                        self.cell(&f.env, &name, true, depth + 1)?;
                    }
                }
            }
            Value::Bytes(b) => {
                self.tag(11);
                if !self.seen(Key::Object(Rc::as_ptr(b) as usize), None) {
                    self.result.live.push(v.clone());
                    self.bytes(b);
                }
            }
            _ if self.pcm && v.captured().is_some() => {
                self.tag(12);
                if !self.seen(Key::Object(v.identity()?), None) {
                    self.result.live.push(v.clone());
                    let (key, args) = v.cache_inputs()?;
                    self.bytes(key.as_bytes());
                    self.index(args.len());
                    for x in args {
                        self.value(&x, depth + 1)?;
                    }
                }
            }
            _ => return None,
        }
        Some(())
    }
}

impl Snapshot {
    pub fn capture(
        vm: &Execution,
        kind: &str,
        env: &Env,
        code: &Code,
        args: &[Value],
        reads: Option<&[String]>,
        skip: Option<&Snapshot>,
    ) -> Option<Self> {
        let result = Self {
            hash: Sha256::new(),
            offsets: code.offsets.iter().map(|at| (vm.file, *at)).collect(),
            refs: IndexMap::new(),
            live: vec![],
            elems: 0,
        };
        let mut visitor = Visitor {
            vm,
            result,
            skip,
            pcm: kind == "pcm",
            can_write: kind == "loop",
        };
        visitor.index(args.len());
        for v in args {
            visitor.value(v, 0)?;
        }
        for name in &code.names {
            visitor.cell(env, name, reads.is_none_or(|set| set.contains(name)), 0)?;
        }
        Some(visitor.result)
    }
    pub fn digest(&self) -> String {
        format!("{:x}", self.hash.clone().finalize())
    }
    pub fn matches(&self, other: &Self) -> bool {
        self.refs.keys().eq(other.refs.keys()) && self.digest() == other.digest()
    }
    pub fn seen(&self) -> HashSet<usize> {
        self.refs
            .keys()
            .filter_map(|k| match k {
                Key::Object(ptr) => Some(*ptr),
                _ => None,
            })
            .collect()
    }
    pub fn writes(&self, vm: &Execution) -> Option<Vec<(usize, Detached)>> {
        let mut seen = self.seen();
        let mut changes = Vec::new();
        for (i, t) in self.refs.values().enumerate() {
            match t {
                Some(Target::Cell(env, k, _)) => {
                    let (_, v, true) = env.lookup(k)? else {
                        return None;
                    };
                    if !scalar(&v) {
                        return None;
                    }
                    changes.push((i, Detached::take(vm, &v, &mut seen)?));
                }
                Some(Target::Empty(a)) => {
                    let a = a.try_borrow().ok()?;
                    let items = a
                        .iter()
                        .map(|v| Detached::take(vm, v, &mut seen))
                        .collect::<Option<_>>()?;
                    changes.push((i, Detached::Array(items, false)));
                }
                None => (),
            }
        }
        Some(changes)
    }
    pub fn replay(&self, vm: &mut Execution, changes: &[(usize, Detached)]) -> Option<()> {
        for (i, v) in changes {
            let (_, Some(target)) = self.refs.get_index(*i)? else {
                return None;
            };
            match target {
                Target::Cell(e, k, _)
                    if !matches!(v, Detached::Array(..) | Detached::Object(..))
                        && e.lookup(k)?.2 => {}
                Target::Empty(a)
                    if matches!(v, Detached::Array(_, false))
                        && a.try_borrow_mut().ok()?.is_empty() => {}
                _ => return None,
            }
        }
        for (i, v) in changes {
            match self.refs.get_index(*i)?.1.as_ref()? {
                Target::Cell(e, k, _) => e.set(k, v.value(vm), 0, false).ok()?,
                Target::Empty(a) => {
                    if let Detached::Array(items, false) = v {
                        a.borrow_mut().extend(items.iter().map(|v| v.value(vm)));
                    }
                }
            }
        }
        Some(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) enum Detached {
    Undefined,
    Null,
    Bool(bool),
    Num(u64),
    Str(String),
    Units(Vec<u16>),
    Array(Vec<Detached>, bool),
    Object(Vec<(String, Detached)>, bool),
}
impl Detached {
    pub fn take(vm: &Execution, v: &Value, seen: &mut HashSet<usize>) -> Option<Self> {
        Self::copy(vm, v, seen, 0)
    }
    fn copy(vm: &Execution, v: &Value, seen: &mut HashSet<usize>, depth: usize) -> Option<Self> {
        if depth > 40 {
            return None;
        }
        Some(match v {
            Value::Undefined => Self::Undefined,
            Value::Null => Self::Null,
            Value::Bool(b) => Self::Bool(*b),
            Value::Num(n) => Self::Num(n.to_bits()),
            Value::Str(s) => Self::Str(s.clone()),
            Value::Units(s) => Self::Units((**s).clone()),
            Value::Array(a) if seen.insert(Rc::as_ptr(a) as usize) => Self::Array(
                a.try_borrow()
                    .ok()?
                    .iter()
                    .map(|v| Self::copy(vm, v, seen, depth + 1))
                    .collect::<Option<_>>()?,
                vm.is_frozen(v),
            ),
            Value::Object(o) if seen.insert(Rc::as_ptr(o) as usize) => Self::Object(
                o.try_borrow()
                    .ok()?
                    .iter()
                    .map(|(k, v)| Some((k.clone(), Self::copy(vm, v, seen, depth + 1)?)))
                    .collect::<Option<_>>()?,
                vm.is_frozen(v),
            ),
            _ => return None,
        })
    }
    pub fn value(&self, vm: &mut Execution) -> Value {
        match self {
            Self::Undefined => Value::Undefined,
            Self::Null => Value::Null,
            Self::Bool(b) => Value::Bool(*b),
            Self::Num(n) => Value::Num(f64::from_bits(*n)),
            Self::Str(s) => Value::Str(s.clone()),
            Self::Units(s) => Value::Units(Rc::new(s.clone())),
            Self::Array(a, frozen) => {
                let value = Value::array(a.iter().map(|v| v.value(vm)).collect());
                if *frozen {
                    vm.freeze_input(&value);
                }
                value
            }
            Self::Object(o, frozen) => {
                let value =
                    Value::object(o.iter().map(|(k, v)| (k.clone(), v.value(vm))).collect());
                if *frozen {
                    vm.freeze_input(&value);
                }
                value
            }
        }
    }
}
