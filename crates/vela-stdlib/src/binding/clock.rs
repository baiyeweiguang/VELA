//! Shared work clock. Absolute boundaries use exact decimal arithmetic.
use crate::{
    number::decimal,
    value::{Types, Value},
};
use num_bigint::BigInt;
use num_rational::BigRational;
pub fn parse_time<T: Types>(v: &Value<T>) -> Option<f64> {
    match v {
        Value::Num(x) => Some(*x),
        Value::Str(text) => {
            let text = text.trim();
            if let Some(ms) = text.strip_suffix("ms") {
                Some(ms.parse::<f64>().ok()? / 1000.)
            } else {
                text.strip_suffix('s').unwrap_or(text).parse().ok()
            }
        }
        _ => None,
    }
}

/// A time mark is a decimal instant. Convert only once after resolving relative
/// offsets or sample positions. Ordinary VELA expressions remain binary64.
pub fn seconds(t: f64) -> BigRational {
    let s = decimal(t);
    let (mantissa, exponent) = s
        .split_once('e')
        .map_or((s.as_str(), 0), |(m, e)| (m, e.parse::<i32>().unwrap()));
    let shift = mantissa.split_once('.').map_or(0, |(_, f)| f.len() as i32) - exponent;
    let n = mantissa
        .replace('.', "")
        .parse::<BigInt>()
        .expect("finite seconds");
    let factor = BigInt::from(10u8).pow(shift.unsigned_abs());
    if shift >= 0 {
        BigRational::new(n, factor)
    } else {
        BigRational::from_integer(n * factor)
    }
}
