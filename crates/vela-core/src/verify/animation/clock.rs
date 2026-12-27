use super::*;
use crate::verify::artifact::attr;
#[derive(Clone, PartialEq)]
pub(in crate::verify) struct Clock {
    pub begin: Q,
    pub period: Q,
}
impl Clock {
    pub fn read(a: &Node) -> Check<Self> {
        fn seconds(s: &str) -> Check<Q> {
            let n = s
                .strip_suffix("ms")
                .or_else(|| s.strip_suffix('s'))
                .unwrap_or(s);
            if !n
                .bytes()
                .all(|b| b.is_ascii_digit() || b".+-eE".contains(&b))
                || n.ends_with('.')
            {
                return Err("Unsupported SVG clock".into());
            }
            decimal(s)
        }
        let begin = a
            .attrs
            .get("begin")
            .map_or_else(|| Ok(Q::zero()), |v| seconds(v))?;
        let period = seconds(attr(a, "dur")?)?;
        if period <= Q::zero() {
            return Err("Expected positive duration".into());
        }
        Ok(Self { begin, period })
    }
    pub fn repeating(a: &Node) -> Check<Self> {
        if attr(a, "repeatCount")? != "indefinite" {
            return Err("Expected an indefinitely repeating animation".into());
        }
        Self::read(a)
    }
    // None denotes the underlying value before activation, including begin⁻.
    pub fn phase(&self, t: &Q, left: bool) -> Option<Q> {
        if t < &self.begin || left && t == &self.begin {
            return None;
        }
        let u = ((t - &self.begin) % &self.period) / &self.period;
        Some(if left && u.is_zero() { Q::one() } else { u })
    }
}
