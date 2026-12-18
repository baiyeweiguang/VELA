use super::*;
use std::collections::HashSet;

/// Immutable host-order views exchanged with local JS modules.
#[derive(Debug)]
pub struct TypedArray {
    pub kind: char,
    pub data: Vec<u8>,
}
impl TypedArray {
    pub fn width(&self) -> usize {
        match self.kind {
            'd' => 8,
            'H' => 2,
            _ => 4,
        }
    }
    pub fn len(&self) -> usize {
        self.data.len() / self.width()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn get(&self, i: usize) -> Option<f64> {
        let bytes = self
            .data
            .get(i.checked_mul(self.width())?..)?
            .get(..self.width())?;
        Some(match self.kind {
            'd' => f64::from_ne_bytes(bytes.try_into().ok()?),
            'f' => f32::from_ne_bytes(bytes.try_into().ok()?) as f64,
            'H' => u16::from_ne_bytes(bytes.try_into().ok()?) as f64,
            'I' => u32::from_ne_bytes(bytes.try_into().ok()?) as f64,
            _ => return None,
        })
    }
    pub fn values(&self) -> Vec<Value> {
        (0..self.len())
            .filter_map(|i| self.get(i).map(Num))
            .collect()
    }
}

impl Value {
    /// Keep isolated UTF-16 units through indexing and slicing. Concatenation
    /// can later combine a high/low pair into a single Unicode scalar.
    pub fn from_units(units: Vec<u16>) -> Self {
        match String::from_utf16(&units) {
            Ok(s) => Str(s),
            Err(_) => Units(Rc::new(units)),
        }
    }
    pub fn units(&self) -> Vec<u16> {
        match self {
            Str(s) => s.encode_utf16().collect(),
            Units(v) => v.as_ref().clone(),
            _ => self.text().encode_utf16().collect(),
        }
    }
    pub(super) fn string_len(&self) -> usize {
        match self {
            Str(s) => s.chars().count(),
            Units(v) => char::decode_utf16(v.iter().copied()).count(),
            _ => 0,
        }
    }
    pub fn truth(&self) -> bool {
        match self {
            Undefined | Unset | Null => false,
            Bool(b) => *b,
            Num(n) => *n != 0. && !n.is_nan(),
            Str(s) => !s.is_empty(),
            Units(s) => !s.is_empty(),
            _ => true,
        }
    }
    pub fn equal(&self, other: &Value) -> bool {
        match (self, other) {
            (Undefined, Undefined) | (Null, Null) | (Unset, Unset) => true,
            (Bool(a), Bool(b)) => a == b,
            (Num(a), Num(b)) => a == b,
            (Str(a), Str(b)) | (Native(a), Native(b)) => a == b,
            (Units(a), Units(b)) => a == b,
            _ => self.identity().is_some_and(|a| Some(a) == other.identity()),
        }
    }
    pub(crate) fn identity(&self) -> Option<usize> {
        Some(match self {
            Object(o) => Rc::as_ptr(o) as usize,
            Array(a) => Rc::as_ptr(a) as usize,
            Collection(c) => Rc::as_ptr(c) as usize,
            Cursor(c) => Rc::as_ptr(c) as usize,
            Matrix(m) => Rc::as_ptr(m) as usize,
            Path2D(p) => Rc::as_ptr(p) as usize,
            Function(f) => Rc::as_ptr(f) as usize,
            Bytes(b) => Rc::as_ptr(b) as usize,
            Typed(t) => Rc::as_ptr(t) as usize,
            Curve(c) => Rc::as_ptr(c) as usize,
            Wave(w) => Rc::as_ptr(w) as usize,
            _ => return None,
        })
    }
    pub(super) fn same_value_zero(&self, b: &Value) -> bool {
        self.equal(b) || matches!((self,b),(Num(x),Num(y)) if x.is_nan()&&y.is_nan())
    }
    pub fn number(&self) -> f64 {
        match self {
            Num(x) => *x,
            Bool(b) => u8::from(*b) as f64,
            Null => 0.,
            Str(s) => number(s),
            Array(_) => number(&self.text()),
            _ => f64::NAN,
        }
    }
    pub fn text(&self) -> String {
        fn render(v: &Value, active: &mut HashSet<usize>) -> String {
            match v {
                Num(x) => decimal(*x),
                Bool(b) => b.to_string(),
                Null => "null".into(),
                Undefined | Unset => "undefined".into(),
                Str(s) => s.clone(),
                Units(s) => String::from_utf16_lossy(s),
                Array(a) => {
                    let id = Rc::as_ptr(a) as usize;
                    if !active.insert(id) {
                        return String::new();
                    }
                    let mut out = String::new();
                    for (i, v) in a.borrow().iter().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        if !matches!(v, Null | Undefined) {
                            out.push_str(&stacker::maybe_grow(64 * 1024, 1024 * 1024, || {
                                render(v, active)
                            }));
                        }
                    }
                    active.remove(&id);
                    out
                }
                Collection(c) => {
                    if c.borrow().is_map {
                        "[object Map]".into()
                    } else {
                        "[object Set]".into()
                    }
                }
                _ => "[object Object]".into(),
            }
        }
        render(self, &mut HashSet::new())
    }
}

impl Vm {
    pub fn text(&mut self, v: &Value, at: usize) -> Result<String> {
        match v {
            Str(_) | Units(_) | Num(_) | Bool(_) | Null | Undefined | Object(_) | Collection(_) => {
                Ok(v.text())
            }
            Array(_) => Ok(self.join_array(v, &[44], at)?.text()),
            Bytes(_) | Typed(_) => Err(type_error(at, "Cannot convert binary data to text")),
            _ => Err(Error::new(
                at,
                "E_UNSUPPORTED",
                "Cannot convert functions or standard objects to text",
            )),
        }
    }
    pub fn primitive(&mut self, v: &Value, at: usize) -> Result<Value> {
        match v {
            Array(_) => self.join_array(v, &[44], at),
            Object(_) | Collection(_) => Ok(Str(self.text(v, at)?)),
            _ => Ok(v.clone()),
        }
    }
    pub fn numeric(&mut self, v: &Value, at: usize) -> Result<f64> {
        match v {
            Bytes(_) | Typed(_) => Err(type_error(at, "Cannot convert binary data to a number")),
            Str(_) | Units(_) => {
                self.charge(at, 1 + v.string_len() / 64, 0)?;
                Ok(v.number())
            }
            Array(_) => Ok(self.join_array(v, &[44], at)?.number()),
            _ => Ok(v.number()),
        }
    }
    pub fn string(&mut self, s: String, at: usize) -> Result<Value> {
        let n = s.chars().count();
        self.charge(at, 1 + n / 64, 4 * n)?;
        if s.len() > self.limits.string {
            let units = s.encode_utf16().count();
            if units > self.limits.string {
                return Err(self.exceeded(at, "string", units));
            }
        }
        Ok(Str(s))
    }
    pub fn unit_string(&mut self, units: Vec<u16>, at: usize) -> Result<Value> {
        let n = units.len();
        self.charge(at, 1 + n / 64, 4 * n)?;
        if n > self.limits.string {
            return Err(self.exceeded(at, "string", n));
        }
        Ok(Value::from_units(units))
    }
    pub(super) fn join_array(&mut self, v: &Value, sep: &[u16], at: usize) -> Result<Value> {
        fn join(
            vm: &mut Vm,
            v: &Value,
            sep: &[u16],
            at: usize,
            seen: &mut HashSet<usize>,
        ) -> Result<Value> {
            let Array(a) = v else { unreachable!() };
            let id = Rc::as_ptr(a) as usize;
            if !seen.insert(id) {
                return Ok(Str(String::new()));
            }
            let a = a.borrow();
            vm.charge(at, a.len(), a.len() * 8)?;
            let mut length = sep.len().saturating_mul(a.len().saturating_sub(1));
            if length > vm.limits.string {
                return Err(vm.exceeded(at, "string", length));
            }
            let mut out = Vec::with_capacity(length);
            for (i, item) in a.iter().enumerate() {
                if i > 0 {
                    out.extend_from_slice(sep);
                }
                let inner;
                let part = match item {
                    Undefined | Null => continue,
                    Array(_) => {
                        inner = stacker::maybe_grow(64 * 1024, 1024 * 1024, || {
                            join(vm, item, &[44], at, seen)
                        })?;
                        &inner
                    }
                    Str(_) | Units(_) => item,
                    _ => {
                        inner = Str(vm.text(item, at)?);
                        &inner
                    }
                };
                let start = out.len();
                match part {
                    Str(s) => out.extend(s.encode_utf16()),
                    Units(units) => out.extend_from_slice(units),
                    _ => unreachable!(),
                }
                length += out.len() - start;
                if length > vm.limits.string {
                    return Err(vm.exceeded(at, "string", length));
                }
            }
            seen.remove(&id);
            vm.unit_string(out, at)
        }
        join(self, v, sep, at, &mut HashSet::new())
    }
    pub(crate) fn callback(&self, f: &Value, at: usize) -> Result<()> {
        if callable(f) {
            Ok(())
        } else {
            Err(type_error(
                at,
                "Expected a compile-time function as the callback",
            ))
        }
    }
}

pub(crate) fn callable(v: &Value) -> bool {
    v.callable()
}
