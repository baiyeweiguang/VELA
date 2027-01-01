use super::*;
use std::collections::HashSet;

impl Execution {
    pub fn text(&mut self, v: &Value, at: usize) -> Result<String> {
        match v {
            Str(_) | Units(_) | Num(_) | Bool(_) | Null | Undefined | Object(_) | Collection(_) => {
                Ok(v.text())
            }
            Array(_) => Ok(self.join_array(v, &[44], at)?.text()),
            Identity(_) => Err(type_error(at, "Identity is not numeric")),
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
                self.budget.charge(at, 1 + v.string_len() / 64, 0)?;
                Ok(v.number())
            }
            Array(_) => Ok(self.join_array(v, &[44], at)?.number()),
            _ => Ok(v.number()),
        }
    }
    pub fn string(&mut self, s: String, at: usize) -> Result<Value> {
        let n = s.chars().count();
        self.budget.charge(at, 1 + n / 64, 4 * n)?;
        if s.len() > self.budget.limits.string {
            let units = s.encode_utf16().count();
            if units > self.budget.limits.string {
                return Err(self.budget.exceeded(at, "string", units));
            }
        }
        Ok(Str(s))
    }
    pub fn unit_string(&mut self, units: Vec<u16>, at: usize) -> Result<Value> {
        let n = units.len();
        self.budget.charge(at, 1 + n / 64, 4 * n)?;
        if n > self.budget.limits.string {
            return Err(self.budget.exceeded(at, "string", n));
        }
        Ok(Value::from_units(units))
    }
    pub(super) fn join_array(&mut self, v: &Value, sep: &[u16], at: usize) -> Result<Value> {
        fn join(
            vm: &mut Execution,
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
            vm.budget.charge(at, a.len(), a.len() * 8)?;
            let mut length = sep.len().saturating_mul(a.len().saturating_sub(1));
            if length > vm.budget.limits.string {
                return Err(vm.budget.exceeded(at, "string", length));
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
                if length > vm.budget.limits.string {
                    return Err(vm.budget.exceeded(at, "string", length));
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
