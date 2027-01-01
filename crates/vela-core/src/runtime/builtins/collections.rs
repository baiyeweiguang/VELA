use super::*;
use std::collections::HashMap;

/// SameValueZero keys retain object identity while coalescing NaNs and signed zero.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
enum Key {
    Missing,
    Null,
    Bool(bool),
    Number(u64),
    Text(String),
    Units(Rc<Vec<u16>>),
    Native(String),
    Object(usize),
    Identity(std::sync::Arc<vela_stdlib::value::Logical>),
}

impl Key {
    fn of(v: &Value) -> Self {
        match v {
            Undefined | Unset => Self::Missing,
            Null => Self::Null,
            Bool(b) => Self::Bool(*b),
            Num(n) if n.is_nan() => Self::Number(f64::NAN.to_bits()),
            Num(n) if *n == 0. => Self::Number(0),
            Num(n) => Self::Number(n.to_bits()),
            Str(s) => Self::Text(s.clone()),
            Units(u) => Self::Units(u.clone()),
            Native(name) => Self::Native(name.clone()),
            Identity(id) => Self::Identity(id.clone()),
            _ => Self::Object(v.identity().expect("reference value")),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Collection {
    pub(crate) is_map: bool,
    index: HashMap<Key, usize>,
    // Deletions leave slots vacant so active cursors see insertion at the end.
    entries: Vec<Option<(Value, Value)>>,
}

impl Collection {
    pub(crate) fn references(&self) -> impl Iterator<Item = &Value> {
        self.entries.iter().flatten().flat_map(|(k, v)| [k, v])
    }

    fn create(is_map: bool) -> Value {
        Value::Collection(Rc::new(RefCell::new(Self {
            is_map,
            index: HashMap::new(),
            entries: vec![],
        })))
    }
    pub(super) fn len(&self) -> usize {
        self.index.len()
    }
    pub(super) fn has_method(&self, key: &str) -> bool {
        ITER.contains(&key)
            || matches!(key, "has" | "delete" | "forEach" | "clear")
            || if self.is_map {
                matches!(key, "get" | "set")
            } else {
                key == "add"
            }
    }
    fn live(&self, vm: &mut Execution, i: &mut usize, at: usize) -> Result<Option<(Value, Value)>> {
        while let Some(entry) = self.entries.get(*i) {
            vm.budget.charge(at, 1, 0)?;
            *i += 1;
            if let Some(kv) = entry {
                return Ok(Some(kv.clone()));
            }
        }
        Ok(None)
    }
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum Mode {
    Raw,
    Entries,
    Keys,
    Values,
}

/// Native iterators stay live until the first exhaustion. A destructuring
/// pattern consumes the same cursor observed by later calls to next().
#[derive(Clone, Debug)]
pub struct Cursor {
    pub(crate) source: Value,
    pos: usize,
    mode: Mode,
}

impl Cursor {
    fn start(source: &Value, mode: Mode) -> Self {
        Self {
            source: source.clone(),
            pos: 0,
            mode,
        }
    }
    pub(super) fn create(source: &Value, name: &str) -> Value {
        let mode = match name {
            "entries" => Mode::Entries,
            "keys" => Mode::Keys,
            _ => Mode::Values,
        };
        Value::Cursor(Rc::new(RefCell::new(Self::start(source, mode))))
    }
    pub fn next(&mut self, vm: &mut Execution, at: usize) -> Result<Option<Value>> {
        let i = self.pos;
        let entry = match &self.source {
            Value::Collection(c) => c.borrow().live(vm, &mut self.pos, at)?,
            Value::Array(a) => {
                let a = a.borrow();
                if i < a.len() {
                    if self.mode != Mode::Raw {
                        vm.budget.charge(at, 1, 0)?;
                    }
                    self.pos += 1;
                    Some((Num(i as f64), a[i].clone()))
                } else {
                    None
                }
            }
            Typed(arr) => {
                self.pos += 1;
                arr.get(i).map(|n| (Undefined, Num(n)))
            }
            Str(s) => s[i..].chars().next().map(|c| {
                self.pos += c.len_utf8();
                (Undefined, Str(c.to_string()))
            }),
            Units(u) if i < u.len() => {
                let n = if matches!(u[i], 0xd800..=0xdbff)
                    && matches!(u.get(i + 1), Some(0xdc00..=0xdfff))
                {
                    2
                } else {
                    1
                };
                self.pos += n;
                Some((Undefined, Value::from_units(u[i..i + n].to_vec())))
            }
            Value::Cursor(cursor) => {
                vm.external.check(&self.source, at)?;
                return cursor.borrow_mut().next(vm, at);
            }
            _ => None,
        };
        let Some((key, value)) = entry else {
            self.source = Undefined;
            return Ok(None);
        };
        Ok(Some(match self.mode {
            Mode::Raw | Mode::Values => value,
            Mode::Keys => key,
            Mode::Entries => {
                vm.budget.capacity(2, at, 2)?;
                Value::array(vec![key, value])
            }
        }))
    }
}

impl Execution {
    pub fn iterable(&mut self, v: &Value, at: usize) -> Result<Cursor> {
        let mode = match v {
            Value::Collection(col) if col.borrow().is_map => Mode::Entries,
            Value::Collection(_) | Value::Cursor(_) | Array(_) | Str(_) | Units(_) | Typed(_) => {
                Mode::Raw
            }
            _ => {
                return Err(type_error(
                    at,
                    "Expected an array, string, Map, Set or iterator",
                ))
            }
        };
        Ok(Cursor::start(v, mode))
    }

    pub(super) fn entry_pair(&mut self, v: &Value, at: usize) -> Result<(Value, Value)> {
        if !matches!(v, Array(_) | Object(_)) {
            return Err(type_error(at, "Expected key-value pairs"));
        }
        Ok((self.get(v, "0", at)?, self.get(v, "1", at)?))
    }

    pub(super) fn collection_new(
        &mut self,
        is_map: bool,
        source: &Value,
        at: usize,
    ) -> Result<Value> {
        let out = Collection::create(is_map);
        if matches!(source, Null | Undefined) {
            return Ok(out);
        }
        let mut iter = self.iterable(source, at)?;
        while let Some(item) = iter.next(self, at)? {
            if is_map {
                let (k, v) = self.entry_pair(&item, at)?;
                self.collection_method("set", &out, &k, &v, at)?;
            } else {
                self.collection_method("add", &out, &item, &item, at)?;
            }
        }
        Ok(out)
    }

    pub(super) fn collection_method(
        &mut self,
        name: &str,
        receiver: &Value,
        key: &Value,
        value: &Value,
        at: usize,
    ) -> Result<Value> {
        let Value::Collection(c) = receiver else {
            unreachable!()
        };
        self.budget.charge(at, 1, 0)?;
        if matches!(name, "set" | "add" | "delete" | "clear") {
            self.external.check(receiver, at)?;
        }
        if name == "forEach" {
            self.callback(key, at)?;
            let mut i = 0;
            loop {
                // Drop the borrow before invoking a callback which may modify the collection.
                let Some((k, v)) = c.borrow().live(self, &mut i, at)? else {
                    break;
                };
                self.call(key.clone(), vec![v, k, receiver.clone()], at)?;
            }
            return Ok(Undefined);
        }
        if matches!(name, "add" | "set") && (key.may_retain() || value.may_retain()) {
            self.globals.record_container(receiver);
        }
        let mut col = c.borrow_mut();
        if name == "clear" {
            self.budget.charge(at, col.len(), 0)?;
            let Collection { index, entries, .. } = &mut *col;
            for (_, slot) in index.drain() {
                entries[slot] = None;
            }
            return Ok(Undefined);
        }
        if ITER.contains(&name) {
            self.budget.charge(at, 1, 128)?;
            return Ok(Cursor::create(receiver, name));
        }
        if matches!(key, Str(_) | Units(_)) {
            self.budget.charge(at, 1 + key.string_len() / 64, 0)?;
        }
        let id = Key::of(key);
        let slot = col.index.get(&id).copied();
        match name {
            "has" => return Ok(Bool(slot.is_some())),
            "get" => {
                return Ok(slot
                    .and_then(|i| col.entries[i].as_ref().map(|e| e.1.clone()))
                    .unwrap_or_default())
            }
            "delete" => {
                if let Some(i) = slot {
                    col.entries[i] = None;
                    col.index.remove(&id);
                }
                return Ok(Bool(slot.is_some()));
            }
            _ => {}
        }
        let i = if let Some(i) = slot {
            i
        } else {
            self.budget.capacity(col.len() + 1, at, 1)?;
            self.budget.charge(at, 1, 128)?;
            let i = col.entries.len();
            col.entries.push(None);
            col.index.insert(id, i);
            i
        };
        let key = if matches!(key,Num(n) if *n==0.) {
            Num(0.)
        } else {
            key.clone()
        };
        let value = if col.is_map {
            value.clone()
        } else {
            key.clone()
        };
        col.entries[i] = Some((key, value));
        Ok(receiver.clone())
    }

    pub(super) fn group_by(
        &mut self,
        source: &Value,
        f: &Value,
        as_map: bool,
        at: usize,
    ) -> Result<Value> {
        self.callback(f, at)?;
        self.budget.charge(at, 1, 128)?;
        let result = if as_map {
            Collection::create(true)
        } else {
            Value::object(IndexMap::new())
        };
        let mut values = self.iterable(source, at)?;
        let mut i = 0;
        while let Some(item) = values.next(self, at)? {
            let key = self.call(f.clone(), vec![item.clone(), Num(i as f64)], at)?;
            i += 1;
            let group = if let Object(obj) = &result {
                let mut obj = obj.borrow_mut();
                let k = self.property_key(&key, at)?;
                if !obj.contains_key(&k) {
                    self.budget.capacity(obj.len() + 1, at, 1)?;
                }
                obj.entry(k)
                    .or_insert_with(|| Value::array(Vec::new()))
                    .clone()
            } else {
                let prev = self.collection_method("get", &result, &key, &Undefined, at)?;
                if matches!(prev, Undefined) {
                    let group = Value::array(Vec::new());
                    self.collection_method("set", &result, &key, &group, at)?;
                    group
                } else {
                    prev
                }
            };
            let Array(group) = group else { unreachable!() };
            let mut group = group.borrow_mut();
            self.budget.capacity(group.len() + 1, at, 1)?;
            group.push(item);
        }
        Ok(result)
    }
}
