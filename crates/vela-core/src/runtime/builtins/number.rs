//! Operators that depend on the program IR.
use crate::ir::Op;
pub(crate) use vela_stdlib::number::{constant, decimal, int32, power, uint32};
pub(super) use vela_stdlib::number::{fixed, parse_float, parse_int, radix_string, whitespace};

pub(crate) fn arithmetic(op: Op, x: f64, y: f64) -> f64 {
    match op {
        Op::Add => x + y,
        Op::Sub => x - y,
        Op::Mul => x * y,
        Op::Div => x / y,
        Op::Rem => x % y,
        Op::Pow => power(x, y),
        Op::BitAnd => (int32(x) & int32(y)) as f64,
        Op::BitOr => (int32(x) | int32(y)) as f64,
        Op::BitXor => (int32(x) ^ int32(y)) as f64,
        Op::Shl => int32(x).wrapping_shl(int32(y) as u32) as f64,
        Op::Shr => int32(x).wrapping_shr(int32(y) as u32) as f64,
        Op::Ushr => (int32(x) as u32).wrapping_shr(int32(y) as u32) as f64,
        _ => unreachable!("operator outside grammar: {op:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitwise_operands_wrap() {
        assert_eq!(int32(-3.9), -3);
        assert_eq!(int32(4294967297.), 1);
        assert_eq!(int32(f64::MAX), 0);
        assert_eq!(int32(f64::NAN), 0);
        assert_eq!(int32(f64::NEG_INFINITY), 0);
        assert_eq!(arithmetic(Op::Shl, 1., -1.), -2147483648.);
        assert_eq!(arithmetic(Op::Ushr, -1., 32.), 4294967295.);
        assert_eq!(arithmetic(Op::Shr, -1., 1.), -1.);
    }

    #[test]
    fn special_floating_point_values() {
        assert!(power(-1., f64::INFINITY).is_nan());
        assert!(power(1., f64::NAN).is_nan());
        assert_eq!(power(f64::NAN, 0.), 1.);
        assert_eq!(power(-0., -3.), f64::NEG_INFINITY);
        assert_eq!(arithmetic(Op::Div, -1., 0.), f64::NEG_INFINITY);
        assert!(arithmetic(Op::Rem, -4., 2.).is_sign_negative());
    }
}
