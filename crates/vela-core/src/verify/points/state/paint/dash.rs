//! Dash lengths and phase live in the stroke's local coordinate system.
//! Preserve on/off parity when reducing a repeated pattern.
use super::*;

#[derive(Clone, PartialEq)]
pub(super) struct Dash<'a> {
    list: Sample<'a>,
    offset: Sample<'a>,
}
impl Default for Dash<'_> {
    fn default() -> Self {
        Self {
            list: Sample::constant("none"),
            offset: Sample::constant("0"),
        }
    }
}
fn length(s: &str) -> Check<Q> {
    let raw = s.trim();
    Sample::constant(raw.strip_suffix("px").unwrap_or(raw))
        .scalar()
        .map_err(|_| "Expected numeric dash lengths or px".into())
}
fn lengths(s: &str, fuel: &mut usize) -> Check<Vec<Q>> {
    if s.trim() == "none" {
        return Ok(vec![]);
    }
    let mut items = vec![];
    for group in s.split(',') {
        if group.trim().is_empty() {
            return Err("Empty dash length".into());
        }
        for v in group.split_ascii_whitespace() {
            charge(fuel, 1)?;
            let n = length(v)?;
            if n.is_negative() || items.len() >= 512 {
                return Err("Invalid or oversized dash list".into());
            }
            items.push(n)
        }
    }
    if items.len() % 2 == 1 {
        items.extend_from_within(..)
    }
    Ok(items)
}
fn pattern(s: &Sample, fuel: &mut usize) -> Check<Vec<Q>> {
    let mut a = lengths(s.from, fuel)?;
    if !s.progress.lo.is_zero() {
        let b = lengths(s.to, fuel)?;
        if a.is_empty() || b.is_empty() {
            return Err("Cannot interpolate a dash list with none".into());
        }
        // Repeat both lists to their smallest common length before interpolation.
        let n = (a.len()..=1024)
            .step_by(a.len())
            .find(|n| n % b.len() == 0)
            .ok_or("Dash interpolation budget exceeded")?;
        charge(fuel, n)?;
        a = a
            .iter()
            .cycle()
            .zip(b.iter().cycle())
            .take(n)
            .map(|(x, y)| x + (y - x) * &s.progress.lo)
            .collect();
    }
    if a.iter().all(Q::is_zero) {
        return Ok(vec![]);
    }
    for n in (2..a.len()).step_by(2) {
        if a.len() % n == 0 && a[n..] == a[..a.len() - n] {
            a.truncate(n);
            break;
        }
    }
    Ok(a)
}
impl<'a> Dash<'a> {
    pub(super) fn update(&mut self, f: &Frame<'a>, i: usize) {
        if f.active("stroke-dasharray", i) {
            self.list = f.value("stroke-dasharray", i, "none")
        }
        if f.active("stroke-dashoffset", i) {
            self.offset = f.value("stroke-dashoffset", i, "0")
        }
    }
    fn phase(&self, period: &Q) -> Check<Q> {
        let Sample {
            from: a,
            to: b,
            progress: t,
            ..
        } = &self.offset;
        let start = length(a)?;
        let offset = &start + (length(b)? - &start) * &t.lo;
        Ok(&offset - (&offset / period).floor() * period)
    }
    pub(super) fn compare(&self, b: &Self, ctx: &mut Comparison) -> Check<()> {
        if self == b {
            return Ok(());
        }
        let left = pattern(&self.list, ctx.fuel)?;
        let right = pattern(&b.list, ctx.fuel)?;
        if left != right {
            let i = left
                .iter()
                .zip(&right)
                .position(|(x, y)| x != y)
                .unwrap_or(left.len().min(right.len()));
            ctx.failure = Some(
                json!({"element":ctx.path,"attribute":"stroke-dasharray","index":i,
                "values":[left.get(i).map(show),right.get(i).map(show)],"lengths":[left.len(),right.len()]}),
            );
        } else if !left.is_empty() {
            let period: Q = left.iter().sum();
            let (x, y) = (self.phase(&period)?, b.phase(&period)?);
            if x != y {
                let d = (&x - &y).abs();
                let distance = (&period - &d).min(d);
                ctx.failure = Some(json!({"element":ctx.path,"attribute":"stroke-dashoffset",
                    "period":show(&period),"phases":[show(&x),show(&y)],"difference":show(&distance),"unit":"local units"}))
            }
        }
        Ok(())
    }
}

// A leaf with an explicit local pattern cannot pass its animated offset
// down to a different dash list. Only reduce phase in that case.
pub(in crate::verify::points::state) fn unchanged(frame: &Frame, fuel: &mut usize) -> Check<bool> {
    if !matches!(
        frame.node.name.as_str(),
        "path" | "line" | "polygon" | "polyline" | "rect" | "circle" | "ellipse"
    ) || !frame.node.attrs.contains_key("stroke-dasharray")
        || !(0..2).all(|i| frame.active("stroke-dashoffset", i))
        || frame.node.attrs.contains_key("pathLength")
        || frame
            .node
            .children
            .iter()
            .any(|a| get(a, "attributeName") == "stroke-dasharray")
    {
        return Ok(false);
    }
    let [a, b] = [0, 1].map(|i| {
        let mut d = Dash::default();
        d.update(frame, i);
        d
    });
    let period: Q = pattern(&a.list, fuel)?.iter().sum();
    Ok(period.is_zero() || a.phase(&period)? == b.phase(&period)?)
}
