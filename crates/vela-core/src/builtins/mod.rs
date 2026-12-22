//! Closed standard library for compile-time VELA values.
mod arrays;
mod collections;
mod json;
mod matrix;
mod number;
mod strings;
mod value;

pub use collections::{Collection, Cursor};
pub use matrix::Matrix;
pub(crate) use number::*;
pub(crate) use value::callable;
pub use value::TypedArray;

use crate::{Env, Error, Result, Value, Vm};
use indexmap::IndexMap;
use std::cell::RefCell;
use std::rc::Rc;
use Value::*;

pub fn globals(env: &Env) {
    for name in [
        "String",
        "Number",
        "Math",
        "Array",
        "Object",
        "Map",
        "Set",
        "JSON",
        "parseFloat",
        "parseInt",
        "matrix",
        "Path2D",
        "camera",
        "getLocalMatrix",
        "getCTM",
    ] {
        env.define(name, Native(name.into()), false);
    }
    env.define("undefined", Undefined, false);
    env.define("Infinity", Num(f64::INFINITY), false);
    env.define("NaN", Num(f64::NAN), false);
}

const ITER: &[&str] = &["keys", "values", "entries"];
const STATIC: &[&str] = &[
    "camera.project",
    "JSON.parse",
    "JSON.stringify",
    "Object.keys",
    "Object.values",
    "Object.entries",
    "Object.fromEntries",
    "Object.groupBy",
    "Map.groupBy",
    "Array.from",
    "Array.isArray",
];
pub(crate) const ARRAY_MUTATORS: &[&str] = &[
    "push", "pop", "shift", "unshift", "fill", "splice", "sort", "reverse",
];
fn array_method_name(name: &str) -> bool {
    ARRAY_MUTATORS.contains(&name) || ARRAY.contains(&name) || ITER.contains(&name)
}
const ARRAY: &[&str] = &[
    "join",
    "slice",
    "map",
    "filter",
    "reduce",
    "forEach",
    "flat",
    "flatMap",
    "concat",
    "toReversed",
    "toSorted",
    "find",
    "findIndex",
    "some",
    "every",
    "includes",
    "at",
];
const STRING: &[&str] = &[
    "padStart",
    "padEnd",
    "slice",
    "split",
    "replace",
    "replaceAll",
    "trim",
    "repeat",
    "startsWith",
    "endsWith",
    "includes",
];

fn type_error(at: usize, message: impl Into<String>) -> Error {
    Error::new(at, "E_TYPE", message)
}

fn argument(args: &[Value], i: usize) -> &Value {
    args.get(i).unwrap_or(&Undefined)
}

fn index(key: &str) -> Option<usize> {
    if key.len() > 10
        || (key.starts_with('0') && key.len() > 1)
        || !key.as_bytes().iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    key.parse().ok()
}

fn method(v: &Value, key: &str) -> Option<Value> {
    let valid = match v {
        Native(name) => match name.as_str() {
            "Math" => {
                if let Some(n) = constant(key) {
                    return Some(Num(n));
                }
                key == "random" || MATH.contains(&key)
            }
            "Number" => matches!(key, "parseFloat" | "parseInt" | "isFinite" | "isInteger"),
            "Array" | "Object" | "Map" | "JSON" | "camera" => {
                let name = format!("{name}.{key}");
                return STATIC.contains(&name.as_str()).then_some(Native(name));
            }
            _ => false,
        },
        Num(_) => matches!(key, "toFixed" | "toString"),
        Str(_) | Units(_) => STRING.contains(&key),
        Array(_) => array_method_name(key),
        Collection(list) => {
            if key == "size" {
                return Some(Num(list.borrow().len() as f64));
            }
            list.borrow().has_method(key)
        }
        Cursor(_) => key == "next",
        Matrix(_) => matches!(key, "T" | "inverse"),
        Path2D(_) => matches!(
            key,
            "getTotalLength" | "getPointAtLength" | "getPathData" | "mapPoints"
        ),
        _ => return crate::model::property(v, key),
    };
    valid.then(|| Native(key.into()))
}

impl Vm {
    pub fn get(&mut self, value: &Value, key: &str, at: usize) -> Result<Value> {
        match value {
            Object(map) => return Ok(map.borrow().get(key).cloned().unwrap_or_default()),
            Bytes(bytes) => {
                return if key == "byteLength" {
                    Ok(Num(bytes.len() as f64))
                } else {
                    Err(type_error(at, "Bytes support only the byteLength property"))
                }
            }
            Wave(w) => return Ok(w.sample_property(key).map(Num).unwrap_or_default()),
            Typed(buf) if key == "byteLength" => return Ok(Num(buf.data.len() as f64)),
            Null | Undefined => {
                return Err(type_error(
                    at,
                    "Cannot read a property of null or undefined",
                ))
            }
            _ => {}
        }
        if let Some(method) = method(value, key) {
            return Ok(method);
        }
        if matches!(value, Array(_) | Str(_) | Units(_) | Typed(_)) {
            let i = index(key);
            if key == "length" || i.is_some() {
                let at_index = |n: usize| i.map_or_else(|| Num(n as f64), |_| Undefined);
                return Ok(match value {
                    Array(a) => {
                        let a = a.borrow();
                        i.and_then(|i| a.get(i))
                            .cloned()
                            .unwrap_or_else(|| at_index(a.len()))
                    }
                    Typed(a) => i
                        .and_then(|i| a.get(i))
                        .map(Num)
                        .unwrap_or_else(|| at_index(a.len())),
                    Str(s) if s.is_ascii() => i
                        .and_then(|i| s.as_bytes().get(i))
                        .map(|b| Str((*b as char).to_string()))
                        .unwrap_or_else(|| at_index(s.len())),
                    _ => {
                        self.charge(at, 1 + value.string_len() / 64, 0)?;
                        let units = value.units();
                        i.and_then(|i| units.get(i))
                            .map(|&u| Value::from_units(vec![u]))
                            .unwrap_or_else(|| at_index(units.len()))
                    }
                });
            }
            if key
                .strip_prefix('-')
                .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
            {
                return Ok(Undefined);
            }
        }
        Err(Error::new(
            at,
            "E_UNSUPPORTED",
            format!("Unsupported property or method '{key}'"),
        ))
    }

    pub fn put(&mut self, value: &Value, key: &str, v: Value, at: usize) -> Result<()> {
        if v.may_retain() {
            self.globals.record_container(value);
        }
        match value {
            Object(map) => {
                let mut map = map.borrow_mut();
                if !map.contains_key(key) {
                    self.capacity(map.len() + 1, at, 1)?;
                }
                map.insert(key.into(), v);
                return Ok(());
            }
            Bytes(_) | Typed(_) => return Err(type_error(at, "Binary data is immutable")),
            Array(a) => {
                let mut a = a.borrow_mut();
                if let Some(i) = index(key) {
                    if i < a.len() {
                        a[i] = v;
                        return Ok(());
                    }
                    if i == a.len() {
                        self.capacity(i + 1, at, 1)?;
                        a.push(v);
                        return Ok(());
                    }
                }
            }
            _ => {}
        }
        Err(Error::new(
            at,
            "E_UNSUPPORTED",
            "Only plain object properties and dense array indices are writable",
        ))
    }

    pub fn own_items(&mut self, v: &Value, at: usize) -> Result<Vec<(String, Value)>> {
        let entries = match v {
            Null | Undefined => return Err(type_error(at, "Cannot enumerate null or undefined")),
            Object(map) => {
                let map = map.borrow();
                self.charge(at, map.len(), map.len() * 16)?;
                let mut entries = map
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect::<Vec<_>>();
                // Stable order for non-index names, numeric order for integer indices.
                entries.sort_by_key(|(k, _)| index(k).unwrap_or(usize::MAX).min(u32::MAX as usize));
                entries
            }
            Array(a) => a
                .borrow()
                .iter()
                .enumerate()
                .map(|(i, v)| (i.to_string(), v.clone()))
                .collect(),
            Str(_) | Units(_) => {
                let seq = self.string_units(v, at)?;
                if seq.len() > self.limits.array {
                    return Err(self.exceeded(at, "array", self.limits.array.saturating_add(1)));
                }
                seq.into_iter()
                    .enumerate()
                    .map(|(i, u)| (i.to_string(), Value::from_units(vec![u])))
                    .collect()
            }
            Typed(a) => a
                .values()
                .into_iter()
                .enumerate()
                .map(|(i, v)| (i.to_string(), v))
                .collect(),
            _ => Vec::new(),
        };
        Ok(entries)
    }

    pub fn construct(&mut self, name: &str, args: Vec<Value>, at: usize) -> Result<Value> {
        self.charge(at, 1, 128)?;
        let v = argument(&args, 0);
        match name {
            "Path2D" => {
                if args.len() > 1 {
                    return Err(type_error(at, "Path2D accepts at most one argument"));
                }
                Ok(Path2D(Rc::new(crate::model::PathData::new(self, v, at)?)))
            }
            "Map" | "Set" => self.collection_new(name == "Map", v, at),
            _ => Err(Error::new(
                at,
                "E_UNSUPPORTED",
                format!("Unsupported constructor '{name}'"),
            )),
        }
    }

    pub fn native(
        &mut self,
        name: &str,
        args: Vec<Value>,
        receiver: Value,
        at: usize,
    ) -> Result<Value> {
        if self.initializing_module
            && matches!(
                name,
                "random" | "camera.project" | "getLocalMatrix" | "getCTM"
            )
        {
            return Err(Error::new(
                at,
                "E_MODULE",
                format!("Cannot call {name} during module initialization"),
            ));
        }
        let a = argument(&args, 0);
        let b = argument(&args, 1);
        let result = match name {
            "Number" => Num(if args.is_empty() {
                0.
            } else {
                self.numeric(a, at)?
            }),
            "String" => {
                if args.is_empty() {
                    Str(String::new())
                } else if matches!(a, Units(_)) {
                    a.clone()
                } else {
                    let s = self.text(a, at)?;
                    self.string(s, at)?
                }
            }
            "isFinite" => Bool(matches!(a,Num(n) if n.is_finite())),
            "isInteger" => Bool(matches!(a,Num(n) if n.fract()==0.)),
            "random" => Num(self.random()),
            "JSON.parse" => return json::parse(self, a, b, at),
            "JSON.stringify" => return json::stringify(self, a, b, argument(&args, 2), at),
            "parseFloat" | "parseInt" => {
                let s = self.text(a, at)?;
                self.charge(at, 1 + s.chars().count() / 64, 0)?;
                Num(if name == "parseFloat" {
                    parse_float(&s)
                } else {
                    parse_int(&s, self.numeric(b, at)?)
                })
            }
            "toString" | "toFixed" if matches!(receiver, Num(_)) => {
                let Num(n) = receiver else { unreachable!() };
                let arg = if name == "toString" && matches!(a, Undefined) {
                    10.
                } else {
                    self.numeric(a, at)?
                };
                return if name == "toString" {
                    if !(2.0..37.0).contains(&arg) {
                        return Err(type_error(at, "The toString radix must be from 2 to 36"));
                    }
                    self.string(radix_string(n, arg as u32), at)
                } else {
                    if arg <= -1. || arg >= 101. {
                        return Err(type_error(
                            at,
                            "The toFixed precision must be from 0 to 100",
                        ));
                    }
                    self.string(fixed(n, arg as usize), at)
                };
            }
            "Array.from" => return self.array_from(a, b, at),
            "Array.isArray" => Bool(matches!(a, Array(_))),
            "Object.groupBy" | "Map.groupBy" => {
                return self.group_by(a, b, name == "Map.groupBy", at)
            }
            "Object.fromEntries" => {
                self.charge(at, 1, 80)?;
                let mut out = IndexMap::new();
                let mut iter = self.iterable(a, at)?;
                while let Some(entry) = iter.next(self, at)? {
                    let (key, value) = self.entry_pair(&entry, at)?;
                    let key = self.property_key(&key, at)?;
                    self.capacity(out.len() + usize::from(!out.contains_key(&key)), at, 1)?;
                    out.insert(key, value);
                }
                Value::object(out)
            }
            "Object.keys" | "Object.values" | "Object.entries" => {
                let mut out = Vec::new();
                for (key, value) in self.own_items(a, at)? {
                    self.capacity(out.len() + 1, at, 1)?;
                    out.push(match name {
                        "Object.entries" => {
                            self.capacity(2, at, 2)?;
                            Value::array(vec![Str(key), value])
                        }
                        "Object.keys" => Str(key),
                        _ => value,
                    });
                }
                Value::array(out)
            }
            "matrix" => return self.matrix_value(&args, at),
            "T" | "inverse" if matches!(receiver, Matrix(_)) => {
                return self.matrix_method(&receiver, name, &args, at)
            }
            "getTotalLength" | "getPointAtLength" | "getPathData" | "mapPoints"
                if matches!(receiver, Path2D(_)) =>
            {
                let Path2D(path) = receiver else {
                    unreachable!()
                };
                if name == "mapPoints" {
                    if args.len() != 1 {
                        return Err(type_error(at, "mapPoints expects one function"));
                    }
                    Path2D(Rc::new(path.map_points(self, a, at)?))
                } else if name == "getPathData" {
                    if !args.is_empty() {
                        return Err(type_error(at, "getPathData takes no arguments"));
                    }
                    path.data(self, at)?
                } else if name == "getTotalLength" {
                    if !args.is_empty() {
                        return Err(type_error(at, "getTotalLength takes no arguments"));
                    }
                    Num(path.metrics(self, at)?.total_length())
                } else {
                    if args.len() != 1 {
                        return Err(type_error(at, "getPointAtLength expects one distance"));
                    }
                    self.charge(at, 32, 256)?;
                    self.capacity(2, at, 2)?;
                    let [x, y] = path
                        .metrics(self, at)?
                        .point_at_length(a.as_num().unwrap_or(f64::NAN), at)?;
                    Value::object(IndexMap::from([("x".into(), Num(x)), ("y".into(), Num(y))]))
                }
            }
            _ if MATH.contains(&name) => {
                // Ignore excess arguments without attempting numeric conversion.
                let argc = match name {
                    "min" | "max" | "hypot" => args.len(),
                    "pow" | "atan2" | "imul" => 2,
                    _ => 1,
                };
                if argc <= 2 {
                    let mut inputs = [f64::NAN; 2];
                    for (i, v) in args.iter().take(argc).enumerate() {
                        inputs[i] = self.numeric(v, at)?;
                    }
                    Num(math_call(name, &inputs[..argc.min(args.len())]))
                } else {
                    let ns = args
                        .iter()
                        .map(|v| self.numeric(v, at))
                        .collect::<Result<Vec<_>>>()?;
                    Num(math_call(name, &ns))
                }
            }
            _ => match &receiver {
                Array(_) if array_method_name(name) => {
                    return self.array_method(name, &receiver, &args, at)
                }
                Str(_) | Units(_) if STRING.contains(&name) => {
                    return self.string_method(name, &receiver, a, b, at)
                }
                Collection(col) if col.borrow().has_method(name) => {
                    return self.collection_method(name, &receiver, a, b, at)
                }
                Cursor(cursor) if name == "next" => {
                    self.capacity(2, at, 2)?;
                    let item = cursor.borrow_mut().next(self, at)?;
                    let done = item.is_none();
                    Value::object(IndexMap::from([
                        ("value".into(), item.unwrap_or_default()),
                        ("done".into(), Bool(done)),
                    ]))
                }
                _ => return self.invoke_extension(name, args, receiver, at),
            },
        };
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iterators_see_appends_until_they_are_exhausted() {
        let mut vm = Vm::new(Default::default());
        let a = Value::array(vec![Num(1.)]);
        let iter = vm.native("entries", vec![], a.clone(), 0).unwrap();
        let mut cursor = vm.iterable(&iter, 0).unwrap();
        assert_eq!(cursor.next(&mut vm, 0).unwrap().unwrap().text(), "0,1");
        vm.put(&a, "1", Num(2.), 0).unwrap();
        assert_eq!(cursor.next(&mut vm, 0).unwrap().unwrap().text(), "1,2");
        assert!(cursor.next(&mut vm, 0).unwrap().is_none());
        vm.put(&a, "2", Num(3.), 0).unwrap();
        assert!(cursor.next(&mut vm, 0).unwrap().is_none());
    }

    #[test]
    fn maps_use_same_value_zero_and_reference_identity() {
        let mut vm = Vm::new(Default::default());
        let a = Value::array(Vec::new());
        let b = Value::array(Vec::new());
        let set = vm
            .construct(
                "Set",
                vec![Value::array(vec![
                    Num(-0.),
                    Num(0.),
                    Bool(false),
                    Num(f64::NAN),
                    Num(f64::NAN),
                    a.clone(),
                    b,
                    a,
                ])],
                0,
            )
            .unwrap();
        assert_eq!(vm.get(&set, "size", 0).unwrap().as_num(), Some(5.));
    }

    #[test]
    fn isolated_code_units_survive_split_and_json() {
        let mut vm = Vm::new(Default::default());
        let text = Str("a😀b".into());
        let pieces = vm
            .native("split", vec![Str("".into())], text.clone(), 0)
            .unwrap();
        assert_eq!(vm.get(&pieces, "length", 0).unwrap().as_num(), Some(4.));
        let high = vm.get(&pieces, "1", 0).unwrap();
        assert_eq!(
            vm.native("JSON.stringify", vec![high], Undefined, 0)
                .unwrap()
                .text(),
            r#""\ud83d""#
        );
        let joined = vm.native("join", vec![Str("".into())], pieces, 0).unwrap();
        assert!(text.equal(&joined));
    }
}
