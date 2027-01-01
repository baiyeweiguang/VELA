//! JavaScript Number arithmetic. All non-bitwise operations stay in binary64.

use num_bigint::BigUint;
use num_traits::ToPrimitive;
use regex::Regex;
use std::sync::LazyLock;

/// The integer quotient modulo 2^32, including for inputs outside i64.
pub fn int32(x: f64) -> i32 {
    // The remainder always fits in i64. Its NaN result for nonfinite
    // inputs casts to zero, as required by ToInt32.
    (x % 4294967296.) as i64 as i32
}

pub fn power(x: f64, y: f64) -> f64 {
    if y == 0.0 {
        1.0
    } else if y.is_nan() || (x.abs() == 1.0 && y.is_infinite()) {
        f64::NAN
    } else {
        x.powf(y)
    }
}

// ECMAScript includes the zero-width no-break space, but not NEL.
pub fn whitespace(c: char) -> bool {
    c == '\u{feff}' || c.is_whitespace() && c != '\u{85}'
}

pub fn uint32(x: f64) -> u32 {
    int32(x) as u32
}

pub fn decimal(x: f64) -> String {
    ryu_js::Buffer::new().format(x).to_owned()
}

pub fn fixed(x: f64, precision: usize) -> String {
    ryu_js::Buffer::new()
        .format_to_fixed(x, precision as u8)
        .to_owned()
}

pub fn radix_string(x: f64, radix: u32) -> String {
    if radix == 10 || x == 0. || !x.is_finite() {
        return decimal(x);
    }
    let base = radix as f64;
    let mut whole = x.abs().trunc();
    let mut fraction = x.abs().fract();
    // Track half an ulp, scaling it along with the remaining fraction.
    let exponent = ((x.abs().to_bits() >> 52) & 2047) as i32;
    let mut tolerance = libm::ldexp(1., (exponent - 1076).max(-1074));
    let mut tail = Vec::new();
    while fraction >= tolerance {
        let v = fraction * base;
        fraction = v.fract();
        tail.push(v as u32);
        tolerance *= base;
        if fraction + tolerance > 1.0 && (fraction > 0.5 || fraction == 0.5 && (v as u32) & 1 != 0)
        {
            while tail.last() == Some(&(radix - 1)) {
                tail.pop();
            }
            if let Some(last) = tail.last_mut() {
                *last += 1;
            } else {
                whole += 1.;
            }
            break;
        }
    }
    let mut digits = Vec::new();
    while whole / base >= 9_007_199_254_740_992. {
        whole /= base;
        digits.push('0');
    }
    while whole != 0. {
        let rem = whole % base;
        digits.push(char::from_digit(rem as u32, radix).unwrap());
        whole = (whole - rem) / base;
    }
    let mut s = String::new();
    if x < 0. {
        s.push('-');
    }
    if digits.is_empty() {
        s.push('0');
    }
    s.extend(digits.into_iter().rev());
    if !tail.is_empty() {
        s.push('.');
        s.extend(
            tail.into_iter()
                .map(|d| char::from_digit(d, radix).unwrap()),
        );
    }
    s
}

static DECIMAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[+-]?(?:Infinity|(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?)").unwrap()
});

fn digits(s: &str, radix: u32, exact: bool) -> f64 {
    let n = s
        .bytes()
        .take_while(|&b| (b as char).is_digit(radix))
        .count();
    if n == 0 || exact && n != s.len() {
        return f64::NAN;
    }
    let v = s[..n].trim_start_matches('0');
    if v.is_empty() {
        return 0.;
    }
    // Skip leading zeros, and bound work on an overflowing integer even for
    // a string with millions of digits. Values are rounded only once.
    if v.len() > 1024 {
        return f64::INFINITY;
    }
    if let Ok(n) = u64::from_str_radix(v, radix) {
        return n as f64;
    }
    BigUint::parse_bytes(v.as_bytes(), radix)
        .and_then(|v| v.to_f64())
        .unwrap_or(f64::INFINITY)
}

pub fn number(s: &str) -> f64 {
    let s = s.trim_matches(whitespace);
    if s.is_empty() {
        return 0.;
    }
    if let [b'0', prefix, ..] = s.as_bytes() {
        let radix = match prefix {
            b'x' | b'X' => 16,
            b'b' | b'B' => 2,
            b'o' | b'O' => 8,
            _ => 0,
        };
        if radix != 0 {
            return digits(&s[2..], radix, true);
        }
    }
    if DECIMAL.find(s).is_some_and(|m| m.end() == s.len()) {
        s.parse().unwrap_or(f64::NAN)
    } else {
        f64::NAN
    }
}

pub fn parse_float(s: &str) -> f64 {
    DECIMAL
        .find(s.trim_start_matches(whitespace))
        .and_then(|m| m.as_str().parse().ok())
        .unwrap_or(f64::NAN)
}

pub fn parse_int(s: &str, radix: f64) -> f64 {
    let mut base = int32(radix);
    if base != 0 && !(2..=36).contains(&base) {
        return f64::NAN;
    }
    let s = s.trim_start_matches(whitespace);
    let mut v = s.strip_prefix(['+', '-']).unwrap_or(s);
    if matches!(base, 0 | 16) && (v.starts_with("0x") || v.starts_with("0X")) {
        base = 16;
        v = &v[2..];
    }
    let n = digits(v, if base == 0 { 10 } else { base as u32 }, false);
    if s.starts_with('-') {
        -n
    } else {
        n
    }
}

pub fn constant(key: &str) -> Option<f64> {
    use std::f64::consts::*;
    Some(match key {
        "PI" => PI,
        "E" => E,
        "SQRT2" => SQRT_2,
        "SQRT1_2" => FRAC_1_SQRT_2,
        _ => return None,
    })
}

// One spelling per function, including the name stored in scene cache keys.
macro_rules! functions {
    ($($id:ident = $name:literal),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
        pub enum Function { $(#[serde(rename = $name)] $id),+ }
        impl Function {
            pub fn resolve(name:&str)->Option<Self>{
                match name { $($name => Some(Self::$id),)+ _ => None }
            }
            pub fn name(self)->&'static str {
                match self { $(Self::$id => $name),+ }
            }
        }
    };
}

functions! {
    Abs="abs", Max="max", Min="min", Floor="floor", Ceil="ceil", Round="round",
    Trunc="trunc", Sqrt="sqrt", Pow="pow", Sin="sin", Cos="cos", Tan="tan",
    Asin="asin", Acos="acos", Atan="atan", Atan2="atan2", Hypot="hypot",
    Log="log", Exp="exp", Imul="imul", Sign="sign", Cbrt="cbrt", Log2="log2",
    Log10="log10", Sinh="sinh", Cosh="cosh", Tanh="tanh",
}

impl Function {
    pub fn arity(self) -> Option<usize> {
        use Function::*;
        match self {
            Min | Max | Hypot => None,
            Pow | Atan2 | Imul => Some(2),
            _ => Some(1),
        }
    }

    pub fn call(self, args: &[f64]) -> f64 {
        use Function::*;
        let x = args.first().copied().unwrap_or(f64::NAN);
        let y = args.get(1).copied().unwrap_or(f64::NAN);
        match self {
            Abs => x.abs(),
            Sqrt => x.sqrt(),
            Pow => power(x, y),
            Exp => x.exp(),
            Log => x.ln(),
            Log2 => x.log2(),
            Log10 => x.log10(),
            Imul => int32(x).wrapping_mul(int32(y)) as f64,
            Sign if x != 0. && !x.is_nan() => x.signum(),
            Sign => x,
            Floor => x.floor(),
            Ceil => x.ceil(),
            Trunc => x.trunc(),
            Round if x.is_finite() && x != 0. => {
                let f = x.floor();
                (f + if x - f >= 0.5 { 1. } else { 0. }).copysign(x)
            }
            Round => x,
            Cbrt if x != 0. && x.is_finite() => {
                let (m, e) = libm::frexp(x.abs());
                libm::ldexp(
                    libm::ldexp(m, e.rem_euclid(3)).powf(1. / 3.),
                    e.div_euclid(3),
                )
                .copysign(x)
            }
            Cbrt => x,
            Sin => crate::math::sincos(x).0,
            Cos => crate::math::sincos(x).1,
            Tan => x.tan(),
            Asin => x.asin(),
            Acos => x.acos(),
            Atan => x.atan(),
            Atan2 => x.atan2(y),
            Sinh => x.sinh(),
            Cosh => x.cosh(),
            Tanh => x.tanh(),
            Hypot => hypot(args),
            Min | Max => {
                let min = self == Min;
                let mut value = if min {
                    f64::INFINITY
                } else {
                    f64::NEG_INFINITY
                };
                for &arg in args {
                    if arg.is_nan() {
                        return f64::NAN;
                    }
                    if arg.total_cmp(&value).is_lt() == min {
                        value = arg;
                    }
                }
                value
            }
        }
    }
}

fn hypot(args: &[f64]) -> f64 {
    if args.iter().any(|v| v.is_infinite()) {
        return f64::INFINITY;
    }
    if args.iter().any(|v| v.is_nan()) {
        return f64::NAN;
    }
    let scale = args.iter().map(|v| v.abs()).fold(0., f64::max);
    if scale == 0. || args.len() == 1 {
        return scale;
    }
    // Scale by a power of two so the largest square cannot overflow. A
    // compensated sum also retains low bits from each multiplication.
    let (_, exponent) = libm::frexp(scale);
    let mut sum = 0.;
    let mut low = 0.;
    for &v in args {
        let s = libm::ldexp(v.abs(), -exponent);
        let p = s * s;
        let next = sum + p;
        low += s.mul_add(s, -p)
            + if sum >= p {
                (sum - next) + p
            } else {
                (p - next) + sum
            };
        sum = next;
    }
    let r = sum.sqrt();
    let result = r + (r.mul_add(-r, sum) + low) / (2. * r);
    libm::ldexp(result, exponent)
}

#[cfg(test)]
mod format_tests {
    use super::*;
    #[test]
    fn javascript_numbers() {
        assert_eq!(decimal(1e21), "1e+21");
        assert_eq!(decimal(-0.), "0");
        assert_eq!(fixed(-1.25, 1), "-1.3");
        assert_eq!(fixed(2.55, 1), "2.5");
        assert_eq!(fixed(1e20, 0), "100000000000000000000");
        assert_eq!(radix_string(0.1, 16), "0.1999999999999a");
        assert_eq!(radix_string(-42., 2), "-101010");
        assert!(number("-0x30").is_nan());
        assert_eq!(number("\u{feff}0b101"), 5.);
        assert_eq!(parse_float("-1e"), -1.);
        assert_eq!(parse_int(" -0xFFpx", 0.), -255.);
        assert!(parse_int("-0", 10.).is_sign_negative());
        assert_eq!(Function::Hypot.call(&[3., 4.]), 5.);
    }
}
