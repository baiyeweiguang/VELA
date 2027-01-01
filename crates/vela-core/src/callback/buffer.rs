//! Copy-based transfer. Offsets are in elements. No VM storage escapes.
use super::*;
use std::rc::Rc;
use std::sync::Arc;
use vela_stdlib::TypedArray;

impl Context<'_> {
    pub fn bytes(&mut self, data: &[u8]) -> Result<V> {
        self.vm
            .budget
            .charge(self.at, 1 + data.len() / 64, data.len())?;
        self.expose(Value::Bytes(Rc::new(Arc::new(data.to_vec()))), true)
    }
    pub fn utf16(&mut self, units: &[u16]) -> Result<V> {
        if units.len() > self.vm.budget.limits.string {
            return Err(self.vm.budget.exceeded(self.at, "string", units.len()));
        }
        self.vm
            .budget
            .charge(self.at, 1 + units.len() / 64, units.len() * 2)?;
        self.expose(Value::from_units(units.to_vec()), false)
    }
    pub fn units(&mut self, v: &V) -> Result<Vec<u16>> {
        let v = self.input(v)?;
        if !matches!(v, Value::Str(_) | Value::Units(_)) {
            return Err(self.error("Expected a string"));
        }
        self.vm.budget.charge(self.at, 1, v.string_len() * 2)?;
        Ok(v.units().to_vec())
    }
    /// f/d are Float32/64, H/I are Uint16/32. Host byte order.
    pub fn typed(&mut self, kind: char, data: Vec<u8>) -> Result<V> {
        let array = TypedArray {
            kind,
            data: data.into(),
        };
        if !matches!(kind, 'f' | 'd' | 'H' | 'I') || array.data.len() % array.width() != 0 {
            return Err(self.error("Invalid typed array layout"));
        }
        self.vm
            .budget
            .charge(self.at, 1 + array.len(), array.data.len())?;
        if !array.values().all(f64::is_finite) {
            return Err(self.error("Expected finite samples"));
        }
        self.expose(Value::Typed(Rc::new(array)), true)
    }
    pub fn buffer(&mut self, v: &V, start: usize, count: usize) -> Result<(char, Vec<u8>)> {
        let value = self.input(v)?;
        let (kind, width, bytes) = match &value {
            Value::Bytes(b) => ('B', 1, b.as_slice()),
            Value::Typed(a) => (a.kind, a.width(), &*a.data),
            _ => return Err(self.error("Expected binary data")),
        };
        let end = start
            .checked_add(count)
            .filter(|&end| end <= bytes.len() / width)
            .ok_or_else(|| self.error("Buffer range outside storage"))?;
        self.vm
            .budget
            .charge(self.at, 1 + count / 64, count * width)?;
        Ok((kind, bytes[start * width..end * width].to_vec()))
    }
    pub fn matrix(&mut self, values: &[f64]) -> Result<V> {
        self.vm.budget.charge(self.at, 1, values.len() * 8)?;
        let m = builtins::Matrix::new(values.to_vec(), self.at)?;
        self.expose(Value::Matrix(Rc::new(m)), true)
    }
    pub fn elements(&mut self, v: &V) -> Result<Vec<f64>> {
        let Value::Matrix(m) = self.input(v)? else {
            return Err(self.error("Expected matrix"));
        };
        self.vm.budget.charge(self.at, 1, m.values.len() * 8)?;
        Ok(m.values.clone())
    }
}

pub(super) fn window(v: &Value) -> Option<(&Arc<Vec<u8>>, usize, usize)> {
    match v {
        Value::Bytes(b) => Some((b, 0, b.len())),
        Value::Typed(a) => Some((a.data.storage(), a.data.offset(), a.data.len())),
        _ => None,
    }
}

impl Context<'_> {
    /// A distinct immutable view into a Bytes value. Offset is in bytes,
    /// count in elements. The input may be unaligned, including for floats.
    pub fn typed_view(
        &mut self,
        storage: &V,
        kind: char,
        byte_offset: usize,
        count: usize,
    ) -> Result<V> {
        let Value::Bytes(b) = self.input(storage)? else {
            return Err(self.error("Expected Bytes storage"));
        };
        let a = TypedArray::view(Arc::clone(&b), kind, byte_offset, count)
            .ok_or_else(|| self.error("Invalid typed view or byte range"))?;
        self.vm
            .budget
            .charge(self.at, 1 + count, std::mem::size_of::<TypedArray>())?;
        if matches!(kind, 'f' | 'd') && !a.values().all(f64::is_finite) {
            return Err(self.error("Expected finite samples"));
        }
        self.expose(Value::Typed(Rc::new(a)), true)
    }
    /// Kind, byte offset and element count, without exposing adjacent data.
    pub fn view_info(&mut self, v: &V) -> Result<(char, usize, usize)> {
        match self.input(v)? {
            Value::Bytes(b) => Ok(('B', 0, b.len())),
            Value::Typed(a) => Ok((a.kind, a.data.offset(), a.len())),
            _ => Err(self.error("Expected binary data")),
        }
    }
    pub fn same_storage(&mut self, a: &V, b: &V) -> Result<bool> {
        let a = self.input(a)?;
        let b = self.input(b)?;
        match (window(&a), window(&b)) {
            (Some((a, ..)), Some((b, ..))) => Ok(Arc::ptr_eq(a, b)),
            _ => Err(self.error("Expected binary data")),
        }
    }
}
