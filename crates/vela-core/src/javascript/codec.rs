//! By-value codec with tagged containers. Binary slots refer to a separate
//! frame, in traversal order, so array values cannot forge buffer offsets.
use super::{error, Json, Result, Value, Vm};
use crate::builtins::TypedArray;
use base64::{engine::general_purpose::STANDARD, Engine};
use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::HashSet,
    io::{self, Write},
    rc::Rc,
};

const META: usize = 16 << 20;
const BINARY: usize = 128 << 20;
const DEPTH: usize = 128;
const COUNT: usize = 1_000_000;

pub(super) fn check(vm: &Vm, at: usize, meta: usize, bytes: usize) -> Result<()> {
    if bytes > vm.limits.export_bytes {
        return Err(vm.exceeded(at, "export_bytes", bytes));
    }
    if meta > META || bytes > BINARY {
        return Err(error(at, "Node.js message exceeds the transfer size limit"));
    }
    Ok(())
}

#[derive(Default)]
struct Frame(Vec<u8>);
impl Write for Frame {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.len() > META - self.0.len() {
            return Err(io::Error::other(
                "Node.js message exceeds the transfer size limit",
            ));
        }
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn metadata(vm: &mut Vm, at: usize, request: &Json) -> Result<Vec<u8>> {
    let mut frame = Frame::default();
    stacker::maybe_grow(1024 * 1024, 4 * 1024 * 1024, || {
        serde_json::to_writer(&mut frame, request)
    })
    .map_err(|e| error(at, e.to_string()))?;
    let n = frame.0.len();
    vm.charge(at, 1 + n / 64, n)?;
    Ok(frame.0)
}

pub(super) fn reply(at: usize, data: &[u8]) -> Result<Json> {
    // Tagged entries add up to three JSON arrays per language object. Bound
    // the envelope itself before allowing serde to exceed its default 128.
    let (mut depth, mut quoted, mut escaped) = (0usize, false, false);
    for &b in data {
        if escaped {
            escaped = false;
            continue;
        }
        match b {
            b'"' => quoted = !quoted,
            b'\\' if quoted => escaped = true,
            b'[' | b'{' if !quoted => {
                depth += 1;
                if depth > DEPTH * 3 + 6 {
                    return Err(error(at, "Node.js value nested too deeply"));
                }
            }
            b']' | b'}' if !quoted => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    let mut decoder = serde_json::Deserializer::from_slice(data);
    decoder.disable_recursion_limit();
    stacker::maybe_grow(2 * 1024 * 1024, 8 * 1024 * 1024, || {
        let result =
            Json::deserialize(&mut decoder).map_err(|_| error(at, "Invalid worker response"))?;
        decoder
            .end()
            .map_err(|_| error(at, "Trailing data in worker response"))?;
        Ok(result)
    })
}

#[derive(Default)]
struct Codec {
    count: usize,
    characters: usize,
    active: HashSet<usize>,
    bytes: Vec<u8>,
}
impl Codec {
    fn visit(&mut self, vm: &mut Vm, at: usize) -> Result<()> {
        self.count += 1;
        if self.count > COUNT {
            return Err(error(at, "Too many values in Node.js message"));
        }
        vm.charge(at, 1, 0)
    }
    fn container(&self, vm: &mut Vm, at: usize, depth: usize, len: usize) -> Result<()> {
        if depth >= vm.limits.depth {
            return Err(vm.exceeded(at, "depth", depth + 1));
        }
        if depth >= DEPTH {
            return Err(error(at, "Node.js value nested too deeply"));
        }
        vm.capacity(len, at, len)?;
        vm.charge(at, 1, 80)
    }
    fn string(&mut self, vm: &mut Vm, at: usize, s: &str) -> Result<String> {
        self.characters += s.chars().count();
        check(vm, at, self.characters, 0)?;
        let Value::Str(value) = vm.string(s.to_owned(), at)? else {
            unreachable!()
        };
        Ok(value)
    }
    fn key(&mut self, vm: &mut Vm, at: usize, key: &str) -> Result<String> {
        if key == "__proto__" {
            return Err(error(at, "Invalid Node.js object property name"));
        }
        self.string(vm, at, key)
    }
    fn binary(&mut self, vm: &mut Vm, at: usize, kind: char, raw: &[u8]) -> Result<Json> {
        check(vm, at, 0, self.bytes.len().saturating_add(raw.len()))?;
        vm.charge(at, 1 + raw.len() / 64, raw.len())?;
        self.bytes.extend_from_slice(raw);
        Ok(json!([kind, raw.len()]))
    }
    fn encode(&mut self, vm: &mut Vm, at: usize, v: &Value, depth: usize) -> Result<Json> {
        use Value::*;
        self.visit(vm, at)?;
        Ok(match v {
            Null => Json::Null,
            Bool(b) => Json::Bool(*b),
            Str(s) => Json::String(self.string(vm, at, s)?),
            Units(s) => {
                let bytes = s.iter().flat_map(|u| u.to_le_bytes()).collect::<Vec<_>>();
                let encoded = STANDARD.encode(bytes);
                self.characters += encoded.len();
                check(vm, at, self.characters, 0)?;
                json!(["s", encoded])
            }
            Num(x) if !x.is_finite() => return Err(error(at, "Node.js requires finite numbers")),
            Num(x) if *x == 0. && x.is_sign_negative() => json!(["z"]),
            Num(x) => Json::from(*x),
            Typed(t) => {
                vm.capacity(t.len(), at, 0)?;
                self.binary(vm, at, t.kind, &t.data)?
            }
            Bytes(b) => self.binary(vm, at, 'b', b)?,
            Object(_) | Array(_) => {
                let id = v.identity().unwrap();
                if !self.active.insert(id) {
                    return Err(error(at, "Circular Node.js argument"));
                }
                let (tag, children) = match v {
                    Object(o) => {
                        let o = o.borrow();
                        self.container(vm, at, depth, o.len())?;
                        let mut children = Vec::new();
                        for (k, value) in o.iter() {
                            let key = self.key(vm, at, k)?;
                            let child = stacker::maybe_grow(64 * 1024, 1024 * 1024, || {
                                self.encode(vm, at, value, depth + 1)
                            })?;
                            children.push(Json::Array(vec![Json::String(key), child]));
                        }
                        ("o", children)
                    }
                    Array(a) => {
                        let a = a.borrow();
                        self.container(vm, at, depth, a.len())?;
                        let mut children = Vec::new();
                        for value in a.iter() {
                            children.push(stacker::maybe_grow(64 * 1024, 1024 * 1024, || {
                                self.encode(vm, at, value, depth + 1)
                            })?);
                        }
                        ("a", children)
                    }
                    _ => unreachable!(),
                };
                self.active.remove(&id);
                Json::Array(vec![Json::String(tag.into()), Json::Array(children)])
            }
            _ => {
                let kind = match v {
                    Undefined | Unset => "undefined",
                    Function(_) | Wave(_) | Native(_) => "function",
                    _ => "object",
                };
                return Err(error(
                    at,
                    format!("Unsupported Node.js argument of type {kind}"),
                ));
            }
        })
    }
    fn decode(
        &mut self,
        vm: &mut Vm,
        at: usize,
        v: &Json,
        binary: &mut &[u8],
        depth: usize,
    ) -> Result<Value> {
        use Value::*;
        self.visit(vm, at)?;
        let invalid = || error(at, "Invalid Node.js value");
        let parts = match v {
            Json::Null => return Ok(Null),
            Json::Bool(b) => return Ok(Bool(*b)),
            Json::String(s) => return Ok(Str(self.string(vm, at, s)?)),
            Json::Number(n) => {
                return Ok(Num(n
                    .as_f64()
                    .filter(|n| n.is_finite())
                    .ok_or_else(invalid)?))
            }
            Json::Array(a) if a.len() == 1 && a[0] == "z" => return Ok(Num(-0.)),
            Json::Array(a) if a.len() == 2 => a,
            _ => return Err(invalid()),
        };
        let tag = parts[0].as_str().ok_or_else(invalid)?;
        let data = &parts[1];
        match tag {
            "b" | "f" | "d" | "H" | "I" => {
                let width = match tag {
                    "b" => 1,
                    "H" => 2,
                    "d" => 8,
                    _ => 4,
                };
                let n = data
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|&n| n <= binary.len() && n % width == 0)
                    .ok_or_else(|| error(at, "Invalid binary length"))?;
                let (chunk, rest) = binary.split_at(n);
                *binary = rest;
                if tag == "b" {
                    vm.charge(at, 1 + n / 64, n)?;
                    return Ok(Bytes(Rc::new(chunk.to_vec())));
                }
                vm.capacity(n / width, at, 0)?;
                vm.charge(at, n / width, n + 80)?;
                let t = TypedArray {
                    kind: tag.as_bytes()[0] as char,
                    data: chunk.to_vec(),
                };
                if matches!(tag, "d" | "f")
                    && (0..t.len()).any(|i| !t.get(i).is_some_and(f64::is_finite))
                {
                    return Err(error(at, "Node.js requires finite numbers"));
                }
                Ok(Typed(Rc::new(t)))
            }
            "s" => {
                let raw = STANDARD
                    .decode(data.as_str().ok_or_else(invalid)?)
                    .map_err(|_| invalid())?;
                if raw.len() % 2 != 0 {
                    return Err(invalid());
                }
                vm.unit_string(
                    raw.chunks_exact(2)
                        .map(|c| u16::from_le_bytes([c[0], c[1]]))
                        .collect(),
                    at,
                )
            }
            "a" | "o" => {
                let children = data.as_array().ok_or_else(invalid)?;
                self.container(vm, at, depth, children.len())?;
                if tag == "a" {
                    let mut out = Vec::new();
                    for child in children {
                        out.push(stacker::maybe_grow(64 * 1024, 1024 * 1024, || {
                            self.decode(vm, at, child, binary, depth + 1)
                        })?);
                    }
                    Ok(Value::array(out))
                } else {
                    let mut out = IndexMap::new();
                    for child in children {
                        let pair = child
                            .as_array()
                            .filter(|v| v.len() == 2)
                            .ok_or_else(invalid)?;
                        let key = self.key(vm, at, pair[0].as_str().ok_or_else(invalid)?)?;
                        if out.contains_key(&key) {
                            return Err(error(at, "Duplicate Node.js key"));
                        }
                        let value = stacker::maybe_grow(64 * 1024, 1024 * 1024, || {
                            self.decode(vm, at, &pair[1], binary, depth + 1)
                        })?;
                        out.insert(key, value);
                    }
                    Ok(Value::object(out))
                }
            }
            _ => Err(invalid()),
        }
    }
}

pub(super) fn encode(vm: &mut Vm, at: usize, args: &[Value]) -> Result<(Vec<Json>, Vec<u8>)> {
    let mut values = Codec::default();
    let items = args
        .iter()
        .map(|v| values.encode(vm, at, v, 0))
        .collect::<Result<_>>()?;
    Ok((items, values.bytes))
}
pub(super) fn decode(vm: &mut Vm, at: usize, v: &Json, mut binary: &[u8]) -> Result<Value> {
    let result = Codec::default().decode(vm, at, v, &mut binary, 0)?;
    if !binary.is_empty() {
        return Err(error(at, "Unused Node.js binary data"));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_typed_slots_preserve_order_and_signed_zero() {
        let mut vm = Vm::new(Default::default());
        let values = vec![
            Value::Bytes(Rc::new(vec![7])),
            Value::Typed(Rc::new(TypedArray {
                kind: 'd',
                data: (-0.25f64).to_ne_bytes().to_vec(),
            })),
            Value::Num(-0.),
            Value::from_units(vec![0xd800]),
        ];
        let (items, bytes) = encode(&mut vm, 0, &values).unwrap();
        let decoded = decode(&mut vm, 0, &json!(["a", items]), &bytes)
            .unwrap()
            .items()
            .unwrap();
        assert!(matches!(&decoded[0],Value::Bytes(b) if **b == [7]));
        assert!(matches!(&decoded[1],Value::Typed(arr) if arr.get(0)==Some(-0.25)));
        assert!(decoded[2].as_num().unwrap().is_sign_negative());
        assert_eq!(decoded[3].units(), vec![0xd800]);
    }

    #[test]
    fn unsupported_arguments_never_reach_the_worker() {
        let mut vm = Vm::new(Default::default());
        for value in [
            Value::Undefined,
            Value::Native("f".into()),
            Value::Num(f64::NAN),
            Value::Num(f64::INFINITY),
            Value::Num(f64::NEG_INFINITY),
            Value::object(IndexMap::from([("__proto__".into(), Value::Null)])),
        ] {
            let err = encode(&mut vm, 42, &[value]).unwrap_err();
            assert_eq!(err.code, "E_NODE");
            assert_eq!(err.at, 42);
        }
    }

    #[test]
    fn aggregate_transfer_caps_and_call_budgets() {
        let mut vm = Vm::new(Default::default());
        vm.limits.export_bytes = usize::MAX;
        check(&vm, 0, META, BINARY).unwrap();
        for (meta, binary) in [(META + 1, 0), (0, BINARY + 1)] {
            assert!(check(&vm, 0, meta, binary)
                .unwrap_err()
                .message
                .contains("size limit"));
        }
        let mut values = Codec {
            characters: META - 1,
            ..Default::default()
        };
        assert!(values
            .string(&mut vm, 0, "ab")
            .unwrap_err()
            .message
            .contains("size limit"));

        let bytes = |n| Value::Bytes(Rc::new(vec![0; n]));
        let typed = |kind, n| {
            Value::Typed(Rc::new(TypedArray {
                kind,
                data: vec![0; n],
            }))
        };
        for (metric, limit, args) in [
            ("export_bytes", 4, vec![bytes(3), bytes(2)]),
            ("export_bytes", 4, vec![typed('I', 4), bytes(1)]),
            ("steps", 0, vec![Value::Null]),
            ("allocation", 4, vec![bytes(5)]),
            ("array", 1, vec![Value::array(vec![Value::Null; 2])]),
            ("array", 1, vec![typed('d', 16)]),
            ("string", 1, vec![Value::Str("😀".into())]),
            ("depth", 1, vec![Value::array(vec![Value::array(vec![])])]),
        ] {
            let mut vm = Vm::new(Default::default());
            assert!(vm.limits.set(metric, limit));
            let err = encode(&mut vm, 123, &args).unwrap_err();
            assert_eq!(err.code, "E_BUDGET");
            assert_eq!(err.at, 123);
            assert_eq!(err.details["budget"]["metric"], metric);
        }
    }

    #[test]
    fn reject_bad_slots_and_circular_values() {
        let mut vm = Vm::new(Default::default());
        for (slot, n) in [
            (json!(["f", 3]), 3),
            (json!(["d", 8]), 7),
            (json!(["H", -2]), 2),
            (json!(["I", true]), 1),
            (json!(["H", 2.0]), 2),
            (json!(["f", 0]), 4),
            (json!(["i", 4]), 4),
            (json!([[], 0]), 0),
            (json!(["b", 10]), 8),
        ] {
            assert_eq!(
                decode(&mut vm, 0, &slot, &[0; 8][..n]).unwrap_err().code,
                "E_NODE"
            );
        }
        let arr = Value::array(vec![]);
        vm.put(&arr, "0", arr.clone(), 0).unwrap();
        let err = encode(&mut vm, 0, std::slice::from_ref(&arr)).unwrap_err();
        vm.put(&arr, "0", Value::Null, 0).unwrap();
        assert!(err.message.contains("Circular"));
    }
}
