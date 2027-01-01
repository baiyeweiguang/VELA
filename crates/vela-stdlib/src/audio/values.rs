//! Adapt shared values at the media boundary.
use super::wave::Input;
use crate::value::{Types, Value};
use crate::Result;
impl<T: Types> crate::audio::wave::Value for Value<T> {
    fn input(&self) -> Input<'_, Self> {
        match self {
            Self::Undefined => Input::Undefined,
            Self::Num(x) => Input::Num(*x),
            Self::Array(a) => Input::Array(a),
            Self::Typed(a) => Input::Typed(a),
            Self::Wave(w) => Input::Wave(w),
            v if v.callable() => Input::Callback,
            _ => Input::Other,
        }
    }
    fn number(x: f64) -> Self {
        Self::Num(x)
    }
}

impl<T: Types> Value<T> {
    pub fn call_library<H: crate::audio::schedule::Sampling<T = T>>(
        &self,
        host: &mut H,
        args: Vec<Self>,
        at: usize,
    ) -> Result<Self> {
        match self {
            Self::Wave(w) => crate::audio::schedule::read(w, host, args, at),
            _ => Err(crate::Error::new(
                at,
                "E_TYPE",
                "Call target is not a function",
            )),
        }
    }
}

impl<T: Types> super::wave::Wave<Value<T>> {
    pub(crate) fn property(&self, key: &str) -> Option<Value<T>> {
        if key == "read" && self.sample_property("frames").is_some() {
            return Some(Value::Native("sample.read".into()));
        }
        Some(
            self.sample_property(key)
                .map(Value::Num)
                .unwrap_or_default(),
        )
    }
}
