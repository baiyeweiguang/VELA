//! Exact rational bounds. Do not use libm or a rounded f64 to discharge a claim.
use super::Check;
use num_bigint::BigInt;
use num_traits::{One, Signed, ToPrimitive, Zero};
pub type Q = num_rational::BigRational;
pub fn int(n: impl Into<BigInt>) -> Q {
    Q::from_integer(n.into())
}
pub fn decimal(raw: &str) -> Check<Q> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 128 {
        return Err("Invalid or oversized decimal".into());
    }
    let (raw, scale) = if let Some(ms) = raw.strip_suffix("ms") {
        (ms, 1000)
    } else {
        (
            raw.strip_suffix('s')
                .or_else(|| raw.strip_suffix("hz"))
                .unwrap_or(raw),
            1,
        )
    };
    let (m, e) = match raw.split_once(['e', 'E']) {
        Some((m, e)) => (
            m,
            e.parse::<i32>()
                .ok()
                .filter(|e| e.unsigned_abs() <= 512)
                .ok_or("Exponent outside the proof budget")?,
        ),
        None => (raw, 0),
    };
    let digits = m.split_once('.').map_or(0, |(_, s)| s.len() as i32);
    let v = m
        .replacen('.', "", 1)
        .parse::<BigInt>()
        .map_err(|_| "Expected a decimal number")?;
    Ok(Q::new(v, BigInt::from(scale)) * int(10).pow(e - digits))
}
pub fn show(q: &Q) -> String {
    if q.is_integer() {
        return q.to_integer().to_string();
    }
    q.to_f64()
        .filter(|n| n.is_finite())
        .map_or_else(|| q.to_string(), |n| n.to_string())
}
#[derive(Clone, Debug, PartialEq)]
pub struct Range {
    pub lo: Q,
    pub hi: Q,
}
impl Range {
    pub fn point(v: Q) -> Self {
        Self {
            lo: v.clone(),
            hi: v,
        }
    }
    pub fn fits(&self, d: &crate::syntax::Domain, integral: bool) -> bool {
        let integer = matches!(d.kind.as_str(), "ℕ" | "ℤ");
        if integer
            && (!(integral || self.singleton().is_ok_and(Q::is_integer))
                || self.lo
                    < int(if d.kind == "ℕ" {
                        0
                    } else {
                        -9007199254740991i64
                    })
                || self.hi > int(9007199254740991i64))
        {
            return false;
        }
        d.bounds.is_none_or(|(a, l, b, r)| {
            let (a, b) = (crate::svg::seconds(a), crate::svg::seconds(b));
            (self.lo > a || l && self.lo == a) && (self.hi < b || r && self.hi == b)
        })
    }
    pub fn singleton(&self) -> Check<&Q> {
        if self.lo == self.hi {
            Ok(&self.lo)
        } else {
            Err("An exact scalar is required".into())
        }
    }
    pub fn describe(&self) -> String {
        if self.lo == self.hi {
            show(&self.lo)
        } else {
            format!("[{}, {}]", show(&self.lo), show(&self.hi))
        }
    }
    pub fn bounded(self) -> Check<Self> {
        if [&self.lo, &self.hi]
            .iter()
            .any(|q| q.numer().bits() > 4096 || q.denom().bits() > 4096)
        {
            return Err("Verification arithmetic budget exceeded".into());
        }
        Ok(self)
    }
    pub fn op(&self, op: &str, r: &Self) -> Check<Self> {
        let (a, b, c, d) = (&self.lo, &self.hi, &r.lo, &r.hi);
        let (lo, hi) = match op {
            "+" => (a + c, b + d),
            "-" | "−" => (a - d, b - c),
            "*" | "·" | "×" | "/" => {
                let z = Q::zero();
                let pairs = if op == "/" {
                    if *c <= z && *d >= z {
                        return Err("Divisor may be zero".into());
                    }
                    [a / c, a / d, b / c, b / d]
                } else {
                    [a * c, a * d, b * c, b * d]
                };
                (
                    pairs.iter().min().unwrap().clone(),
                    pairs.into_iter().max().unwrap(),
                )
            }
            "%" => {
                let (x, y) = (self.singleton()?, r.singleton()?);
                if !x.is_integer() || !y.is_integer() || !y.is_positive() {
                    return Err("Modulo requires integers and a positive modulus".into());
                }
                let rem = ((x % y) + y) % y;
                (rem.clone(), rem)
            }
            "^" | "**" => {
                let n = r
                    .singleton()?
                    .to_integer()
                    .to_i32()
                    .filter(|i| (0..=32).contains(i))
                    .ok_or("Expected an exponent in 0..32")?;
                if !c.is_integer() {
                    return Err("Expected an integer exponent".into());
                }
                if n == 0 {
                    return Ok(Self::point(Q::one()));
                }
                if n % 2 == 1 {
                    (a.pow(n), b.pow(n))
                } else {
                    let range = self.abs();
                    (range.lo.pow(n), range.hi.pow(n))
                }
            }
            _ => return Err(format!("Unsupported arithmetic operator {op}")),
        };
        Self { lo, hi }.bounded()
    }
    pub fn sqrt(&self) -> Check<Self> {
        if self.lo < Q::zero() {
            return Err("Square root may be undefined".into());
        }
        let root = |x: &Q, upper: bool| {
            let scale = int(1u64 << 48);
            let floor = (x * &scale * &scale).to_integer().sqrt();
            let q = int(floor) / &scale;
            if upper && q.pow(2) < *x {
                q + Q::one() / scale
            } else {
                q
            }
        };
        let exact = |x: &Q, up| {
            let q = Q::new(x.numer().sqrt(), x.denom().sqrt());
            if q.pow(2) == *x {
                q
            } else {
                root(x, up)
            }
        };
        Self {
            lo: exact(&self.lo, false),
            hi: exact(&self.hi, true),
        }
        .bounded()
    }
    pub fn abs(&self) -> Self {
        let (x, y) = (self.lo.abs(), self.hi.abs());
        let lo = if self.lo <= Q::zero() && self.hi >= Q::zero() {
            Q::zero()
        } else {
            x.clone().min(y.clone())
        };
        Self { lo, hi: x.max(y) }
    }
    pub fn compare(&self, op: &str, r: &Self) -> Check<bool> {
        let definitely = |yes, no| {
            if yes {
                Ok(true)
            } else if no {
                Ok(false)
            } else {
                Err("Bounds overlap".into())
            }
        };
        match op {
            "=" | "==" | "===" => definitely(
                self.lo == self.hi && r.lo == r.hi && self.lo == r.lo,
                self.hi < r.lo || r.hi < self.lo,
            ),
            "!=" | "!==" | "≠" => self.compare("=", r).map(|v| !v),
            "<" => definitely(self.hi < r.lo, self.lo >= r.hi),
            "≤" | "<=" => definitely(self.hi <= r.lo, self.lo > r.hi),
            ">" => r.compare("<", self),
            "≥" | ">=" => r.compare("≤", self),
            _ => Err("Unsupported comparison".into()),
        }
    }
}
