use super::*;
use crate::verify::artifact::attr;
#[derive(Clone, Copy, PartialEq)]
enum Playback {
    Repeat,
    Freeze,
    Remove,
}

/// The left limit at a finite end is still moving. At the end itself
/// the same value is held with zero velocity.
#[derive(PartialEq)]
pub(in crate::verify) enum Phase {
    Underlying,
    Active(Q),
    Held,
}

#[derive(Clone, PartialEq)]
pub(in crate::verify) struct Clock {
    pub begin: Q,
    pub period: Q,
    playback: Playback,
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
        let playback = match (get(a, "repeatCount"), get(a, "fill")) {
            ("indefinite", "" | "remove" | "freeze") => Playback::Repeat,
            ("" | "1", "freeze") => Playback::Freeze,
            ("" | "1", "" | "remove") => Playback::Remove,
            _ => return Err("Unsupported SVG repeatCount or fill".into()),
        };
        Ok(Self {
            begin,
            period,
            playback,
        })
    }

    /// Interval solvers can follow repeating or frozen tracks. A removed
    /// track can jump back to its base, which the instant decoder handles.
    pub fn track(a: &Node) -> Check<Self> {
        let c = Self::read(a)?;
        if c.playback == Playback::Remove {
            return Err("Finite SVG motion needs fill=freeze for interval verification".into());
        }
        Ok(c)
    }

    pub fn repeats(&self) -> bool {
        self.playback == Playback::Repeat
    }

    pub fn phase(&self, t: &Q, left: bool) -> Phase {
        if t < &self.begin || left && t == &self.begin {
            return Phase::Underlying;
        }
        let local = t - &self.begin;
        if self.repeats() {
            let u = (local % &self.period) / &self.period;
            return Phase::Active(if left && u.is_zero() { Q::one() } else { u });
        }
        if local < self.period || left && local == self.period {
            Phase::Active(local / &self.period)
        } else if self.playback == Playback::Freeze {
            Phase::Held
        } else {
            Phase::Underlying
        }
    }
}
