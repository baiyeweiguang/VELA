//! Bind builtins to VELA values, callbacks and execution budgets.
mod arrays;
mod collections;
mod json;
mod matrix;
mod motion;
mod number;
mod strings;
mod value;

pub use collections::{Collection, Cursor};
pub use matrix::Matrix;
pub(crate) use number::*;
pub(crate) use value::callable;
use vela_stdlib::number::Function as MathFn;
pub use vela_stdlib::TypedArray;

use crate::{Env, Error, Execution, Result, Value};
use indexmap::IndexMap;
use std::cell::RefCell;
use std::rc::Rc;
use vela_stdlib::value::Value::*;

pub fn globals(env: &Env) {
    let names = [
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
        "translate",
        "rotate",
        "scale",
        "timeline",
        "keyframes",
        "Path2D",
        vela_stdlib::binding::INPUT,
        "getLocalMatrix",
        "getCTM",
    ];
    env.reserve(names.len() + 3);
    for name in names {
        env.define(name, Native(name.into()), false);
    }
    env.define("undefined", Undefined, false);
    env.define("Infinity", Num(f64::INFINITY), false);
    env.define("NaN", Num(f64::NAN), false);
}

const ITER: &[&str] = &["keys", "values", "entries"];
const STATIC: &[&str] = &[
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
                key == "random" || MathFn::resolve(key).is_some()
            }
            "Number" => matches!(key, "parseFloat" | "parseInt" | "isFinite" | "isInteger"),
            "Array" | "Object" | "Map" | "JSON" | vela_stdlib::binding::INPUT => {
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
        _ => return None,
    };
    valid.then(|| Native(key.into()))
}

impl Execution {
    pub fn get(&mut self, value: &Value, key: &str, at: usize) -> Result<Value> {
        match value {
            Array(_) if key == "placements" => return self.child_placements(value, at),
            Identity(_) if key == "child" => return Ok(Native("@identity.child".into())),
            Native(name) if name == vela_stdlib::binding::INPUT => {
                return Ok(self.library_input.field(key));
            }
            Object(map) => {
                return match map.borrow().get(key) {
                    Some(v) => Ok(v.clone()),
                    None if self.is_namespace(value) => Err(Error::new(
                        at,
                        "E_EXPORT",
                        format!("Module does not export {key}"),
                    )),
                    None => Ok(Undefined),
                }
            }
            Bytes(bytes) => {
                return if key == "byteLength" {
                    Ok(Num(bytes.len() as f64))
                } else {
                    Err(type_error(at, "Bytes support only the byteLength property"))
                }
            }

            Typed(buf) if key == "byteLength" => return Ok(Num(buf.data.len() as f64)),
            Null | Undefined => {
                return Err(type_error(
                    at,
                    "Cannot read a property of null or undefined",
                ))
            }
            _ => {}
        }
        if let Some(method) =
            method(value, key).or_else(|| self.providers.and_then(|p| (p.property)(value, key)))
        {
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
                        self.budget.charge(at, 1 + value.string_len() / 64, 0)?;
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
        self.require_mutable(value, at)?;
        if v.may_retain() {
            self.globals.record_container(value);
        }
        match value {
            Object(map) => {
                let mut map = map.borrow_mut();
                if !map.contains_key(key) {
                    self.budget.capacity(map.len() + 1, at, 1)?;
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
                        self.budget.capacity(i + 1, at, 1)?;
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
            Native(name) if name == vela_stdlib::binding::INPUT => {
                return self.own_items(&self.library_input.clone(), at);
            }
            Object(map) => {
                let map = map.borrow();
                self.budget.charge(at, map.len(), map.len() * 16)?;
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
                if seq.len() > self.budget.limits.array {
                    return Err(self.budget.exceeded(
                        at,
                        "array",
                        self.budget.limits.array.saturating_add(1),
                    ));
                }
                seq.into_iter()
                    .enumerate()
                    .map(|(i, u)| (i.to_string(), Value::from_units(vec![u])))
                    .collect()
            }
            Typed(a) => a
                .values()
                .enumerate()
                .map(|(i, v)| (i.to_string(), Num(v)))
                .collect(),
            _ => Vec::new(),
        };
        Ok(entries)
    }

    pub fn construct(&mut self, name: &str, args: Vec<Value>, at: usize) -> Result<Value> {
        self.budget.charge(at, 1, 128)?;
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
        if self.observation.inspecting
            && !(matches!(
                name,
                "assert"
                    | "error"
                    | "String"
                    | "Number"
                    | "isFinite"
                    | "isInteger"
                    | "project"
                    | "translate"
                    | "rotate"
                    | "scale"
                    | "matrix"
                    | "skewX"
                    | "skewY"
                    | "timeline"
                    | "keyframes"
            ) || MathFn::resolve(name).is_some())
        {
            return Err(Error::new(
                at,
                "E_READONLY",
                format!("Cannot call {name} during inspection"),
            ));
        }
        if self.initializing_module
            && matches!(name, "random" | "getLocalMatrix" | "getCTM" | "println")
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
            "inspect" => return self.inspect_fragment(a, b, at),
            "assert" if a.truth() => return Ok(Undefined),
            "assert" | "error" => {
                let message = self.text(if name == "assert" { b } else { a }, at)?;
                let code = if name == "error" && !matches!(b, Undefined) {
                    self.text(b, at)?
                } else {
                    name.to_uppercase()
                };
                let mut error = Error::new(at, "E_USER", format!("[{code}] {message}"));
                error.details.insert("user_code".into(), code.into());
                return Err(error);
            }
            "println" => return self.print_line(&args, at),
            "Number" if args.is_empty() => Num(0.),
            "Number" => Num(self.numeric(a, at)?),
            "String" if args.is_empty() => Str(String::new()),
            "String" if matches!(a, Units(_)) => a.clone(),
            "String" => {
                let s = self.text(a, at)?;
                self.string(s, at)?
            }
            "isFinite" => Bool(matches!(a,Num(n) if n.is_finite())),
            "isInteger" => Bool(matches!(a,Num(n) if n.fract()==0.)),
            "random" => Num(self.random()),
            "JSON.parse" => return json::parse(self, a, b, at),
            "JSON.stringify" => return json::stringify(self, a, b, argument(&args, 2), at),
            "parseFloat" | "parseInt" => {
                let s = self.text(a, at)?;
                self.budget.charge(at, 1 + s.chars().count() / 64, 0)?;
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
                self.budget.charge(at, 1, 80)?;
                let mut out = IndexMap::new();
                let mut iter = self.iterable(a, at)?;
                while let Some(entry) = iter.next(self, at)? {
                    let (key, value) = self.entry_pair(&entry, at)?;
                    let key = self.property_key(&key, at)?;
                    self.budget.capacity(
                        out.len() + usize::from(!out.contains_key(&key)),
                        at,
                        1,
                    )?;
                    out.insert(key, value);
                }
                Value::object(out)
            }
            "Object.keys" | "Object.values" | "Object.entries" => {
                let mut out = Vec::new();
                for (key, value) in self.own_items(a, at)? {
                    self.budget.capacity(out.len() + 1, at, 1)?;
                    out.push(match name {
                        "Object.entries" => {
                            self.budget.capacity(2, at, 2)?;
                            Value::array(vec![Str(key), value])
                        }
                        "Object.keys" => Str(key),
                        _ => value,
                    });
                }
                Value::array(out)
            }
            "matrix" => return self.matrix_value(&args, at),
            "translate" | "rotate" | "scale" => return self.affine_value(name, &args, at),
            "timeline" => return motion::timeline(self, &args, at),
            "keyframes" => return motion::keyframes(self, &args, at),
            "T" | "inverse" if matches!(receiver, Matrix(_)) => {
                return self.matrix_method(&receiver, name, &args, at)
            }
            _ => {
                if let Some(f) = MathFn::resolve(name) {
                    // Ignore excess arguments without attempting numeric conversion.
                    let argc = f.arity().unwrap_or(args.len()).min(args.len());
                    let eval = match &args[..argc] {
                        [] => f.call(&[]),
                        [x] => f.call(&[self.numeric(x, at)?]),
                        [x, y] => f.call(&[self.numeric(x, at)?, self.numeric(y, at)?]),
                        values => f.call(
                            &values
                                .iter()
                                .map(|v| self.numeric(v, at))
                                .collect::<Result<Vec<_>>>()?,
                        ),
                    };
                    return Ok(Num(eval));
                }
                match &receiver {
                    Path2D(path) => match (name, args.as_slice()) {
                        ("mapPoints", [f]) => Path2D(Rc::new(path.map_points(self, f, at)?)),
                        ("getPathData", []) => path.data(self, at)?,
                        ("getTotalLength", []) => Num(path.metrics(self, at)?.total_length()),
                        ("getPointAtLength", [d]) => {
                            self.budget.charge(at, 32, 256)?;
                            self.budget.capacity(2, at, 2)?;
                            let [x, y] = path
                                .metrics(self, at)?
                                .point_at_length(d.as_num().unwrap_or(f64::NAN), at)?;
                            Value::object(IndexMap::from([
                                ("x".into(), Num(x)),
                                ("y".into(), Num(y)),
                            ]))
                        }
                        ("mapPoints", _) => {
                            return Err(type_error(at, "mapPoints expects one function"))
                        }
                        ("getPointAtLength", _) => {
                            return Err(type_error(at, "getPointAtLength expects one distance"))
                        }
                        ("getPathData" | "getTotalLength", _) => {
                            return Err(type_error(at, format!("{name} takes no arguments")))
                        }
                        _ => return self.invoke_extension(name, args, receiver, at),
                    },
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
                        self.external.check(&receiver, at)?;
                        self.budget.capacity(2, at, 2)?;
                        let item = cursor.borrow_mut().next(self, at)?;
                        let done = item.is_none();
                        Value::object(IndexMap::from([
                            ("value".into(), item.unwrap_or_default()),
                            ("done".into(), Bool(done)),
                        ]))
                    }
                    _ => return self.invoke_extension(name, args, receiver, at),
                }
            }
        };
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iterators_see_appends_until_they_are_exhausted() {
        let mut vm = Execution::new(Default::default());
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
        let mut vm = Execution::new(Default::default());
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
        let mut vm = Execution::new(Default::default());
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
