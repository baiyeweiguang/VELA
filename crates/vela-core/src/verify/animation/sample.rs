//! Decode an instant from the delivered animation, including the side of a reset.
use super::*;

#[derive(Clone, PartialEq)]
pub(in crate::verify) struct Sample<'a> {
    pub from: &'a str,
    pub to: &'a str,
    pub progress: Range,
    pub rate: Range,
    // Equal enclosures alone cannot certify equality. For inexact samples
    // of this attribute, require the same input to the same timing curve.
    pub(in crate::verify) phase: Option<Q>,
}
impl<'a> Sample<'a> {
    pub fn constant(s: &'a str) -> Self {
        Self {
            from: s,
            to: s,
            progress: scalar(0),
            rate: scalar(0),
            phase: None,
        }
    }
    pub fn scalar(&self) -> Check<Q> {
        self.component(false)?.singleton().cloned()
    }
    pub fn component(&self, rate: bool) -> Check<Range> {
        let number = |s: &str| {
            if s.bytes()
                .all(|c| c.is_ascii_digit() || b"+-.eE".contains(&c))
            {
                decimal(s)
            } else {
                Err("Expected a unitless SVG value".into())
            }
        };
        let x = number(self.from)?;
        let d = number(self.to)? - &x;
        if rate {
            interpolate(&Q::zero(), &d, &self.rate)
        } else {
            interpolate(&x, &d, &self.progress)
        }
    }
}
pub(in crate::verify) fn sample<'a>(
    a: &'a Node,
    at: &Instant,
    velocity: bool,
    fuel: &mut usize,
) -> Check<Option<Sample<'a>>> {
    if !keyframes::allowed(a, &["fill"])
        || !matches!(get(a, "calcMode"), "" | "linear" | "spline")
        || !matches!(get(a, "fill"), "" | "remove" | "freeze")
    {
        return Err("Expected linear or spline SVG keyframes".into());
    }
    let clock = Clock::read(a)?;
    let Some(local_phase) = clock.phase(&at.0, at.1) else {
        return Ok(None);
    };
    let t = &at.0 - clock.begin;
    let dur = clock.period;
    let mut moving = velocity;
    let phase = match get(a, "repeatCount") {
        "indefinite" => local_phase,
        "" | "1" if t > dur || t == dur && !at.1 => {
            if get(a, "fill") != "freeze" {
                return Ok(None);
            }
            moving = false;
            Q::one()
        }
        "" | "1" => t / &dur,
        _ => return Err("Unsupported repeat count".into()),
    };
    let mut values = keyframes::values(a)?;
    for value in &mut values {
        *value = value.trim();
    }
    charge(fuel, values.len())?;
    let (times, curves) = keyframes::grid(a, values.len())?;
    // At a knot use the incident segment on the requested side. A frozen
    // value has zero derivative even when it equals the last keyframe.
    let i = times
        .partition_point(|v| v < &phase || (*v == phase && !(moving && at.1)))
        .saturating_sub(1);
    if i + 1 == values.len() || (!moving && phase == times[i]) || values[i] == values[i + 1] {
        return Ok(Some(Sample::constant(values[i])));
    }
    let span = &times[i + 1] - &times[i];
    let (progress, rate) =
        spline::progress(curves.get(i), (&phase - &times[i]) / &span, moving, fuel)?;
    let rate = if moving {
        rate.op("/", &Range::point(span * dur))?
    } else {
        rate
    };
    let phase = (progress.lo != progress.hi || rate.lo != rate.hi).then_some(phase);
    Ok(Some(Sample {
        from: values[i],
        to: values[i + 1],
        progress,
        rate,
        phase,
    }))
}
