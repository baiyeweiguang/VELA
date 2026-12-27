//! Evidence for inconclusive proofs. Bounds belong to a closed interval, never
//! to a failed midpoint probe. Only a replayed point may become a witness.
use super::number::{int, Range, Q};
use num_traits::Signed;
use serde_json::{json, Value as Json};

pub(super) const MAX_SUBDIVISION: usize = 16;

#[derive(Default)]
pub(super) struct Trace {
    pub condition: Option<usize>,
    pub intervals: usize,
    pub probes: usize,
    pub peak_time: Option<Q>,
    pub probing: Option<Q>,
    pub sampled: Option<(Q, Range, bool)>,
    pub span: Option<(Range, usize)>,
    pub comparison: Option<(Range, String, Range)>,
    pub state: Option<Json>,
    pub objects: Vec<String>,
    pub visible: bool,
    pub blocked_element: Option<String>,
    pub local_objects: Vec<String>,
    pub chain: usize,
    pub symbolic: usize,
    pub bounds: usize,
}

fn category(reason: &str) -> &'static str {
    match reason {
        "Verification budget exceeded"
        | "Trajectory proof budget exceeded"
        | "Linear proof budget exceeded" => "step_limit",
        "Bounds overlap at SVG time resolution" | "Inconclusive interpolation bound" => {
            "subdivision_depth"
        }
        "Geometry bounds overlap tolerance" => "numeric_precision",
        "Bounds overlap"
        | "Inconclusive Bézier displacement bound"
        | "Inconclusive ellipse displacement bound"
        | "Inconclusive stroke width under a nonuniform transform" => "inconclusive_bounds",
        "Region cell limit exceeded"
        | "Visibility layer budget exceeded"
        | "Frame comparison budget exceeded" => "geometry_limit",
        "SVG interval budget exceeded" => "interval_limit",
        "Verification arithmetic budget exceeded"
        | "Exponent outside the proof budget"
        | "Affine coefficient budget exceeded" => "arithmetic_limit",
        "Verification call depth exceeded" | "Trajectory depth limit" => "call_depth",
        "Path budget exceeded" | "Linear elimination budget exceeded" | "Linear path too large" => {
            "path_limit"
        }
        s if s.ends_with("enumeration budget") => "enumeration_limit",
        _ => "unsupported",
    }
}

// Decimal summaries round outwards, including for negative coordinates.
// Preserve the exact rational endpoints for programmatic consumers.
pub(super) fn decimal(x: &Q, upper: bool) -> String {
    let n = x * int(1_000_000_000);
    let rounded = if upper { n.ceil() } else { n.floor() }.to_integer();
    let digits = rounded.to_string();
    let sign = if digits.starts_with('-') { "-" } else { "" };
    let padded = format!("{:0>10}", digits.trim_start_matches('-'));
    let (whole, fract) = padded.split_at(padded.len() - 9);
    let text = format!("{sign}{whole}.{fract}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

// For a compact pair of vectors, mark rounded components explicitly. The
// error and machine-readable endpoints always retain the full enclosure.
pub(super) fn compact(r: &Range) -> String {
    let lo = decimal(&r.lo, false);
    let hi = decimal(&r.hi, true);
    if lo == hi {
        return lo;
    }
    let scale = int(10_000_000);
    let rounded = (&r.lo * &scale).round();
    if rounded == (&r.hi * &scale).round() {
        return format!("≈{}", decimal(&(rounded / scale), false));
    }
    format!("[{lo}, {hi}]")
}

pub(super) fn enclosure(r: &Range) -> Json {
    let a = decimal(&r.lo, false);
    let b = decimal(&r.hi, true);
    let display = if a == b { a } else { format!("[{a}, {b}]") };
    json!({"lo":r.lo.to_string(),"hi":r.hi.to_string(),"display":display})
}

// A decimal converted through f64 can hide the very difference that refutes
// an exact comparison. Prefer a terminating decimal, then an exact fraction.
pub(super) fn exact(q: &Q) -> String {
    let short = super::number::show(q);
    if super::number::decimal(&short).as_ref() == Ok(q) {
        return short;
    }
    let scaled = q * int(10).pow(24);
    if !scaled.is_integer() {
        return q.to_string();
    }
    let digits = format!("{:0>25}", scaled.to_integer().abs().to_string());
    let (whole, fraction) = digits.split_at(digits.len() - 24);
    let sign = if q.is_negative() { "-" } else { "" };
    format!("{sign}{whole}.{fraction}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .into()
}

pub(super) fn scalar_failure(detail: &mut Json, x: &Range, y: &Range) {
    let (Ok(x), Ok(y)) = (x.singleton(), y.singleton()) else {
        return;
    };
    if x == y {
        return;
    }
    let delta = (x - y).abs();
    detail["difference"] = json!(exact(&delta));
    if super::number::show(x) == super::number::show(y) {
        let (a, b) = (exact(x), exact(y));
        detail["left"] = json!(a);
        detail["right"] = json!(b);
        detail["display"] = json!(format!("{a} vs {b} · |Δ| {}", exact(&delta)));
    }
}

impl Trace {
    pub fn object(&mut self, id: &str) {
        if self.objects.len() < 8 && !self.objects.iter().any(|s| s == id) {
            self.objects.push(id.to_string());
        }
    }
    // Track only evaluated instants. The enclosing range and the extremal
    // sampled bound are useful for inspection but never decide a claim.
    pub fn observe(&mut self, op: &str, v: &Range) {
        let Some(t) = &self.probing else {
            return;
        };
        let minimum = matches!(op, "≥" | ">=" | ">");
        if self.sampled.as_ref().is_none_or(|(_, r, m)| {
            *m == minimum && if minimum { v.hi < r.hi } else { v.lo > r.lo }
        }) {
            self.sampled = Some((t.clone(), v.clone(), minimum));
        }
    }

    pub fn unknown(&self, reason: &str) -> Json {
        let kind = if self.visible
            && matches!(
                reason,
                "Containment needs an exact target region"
                    | "Expected fixed rectilinear regions"
                    | "Cannot establish nonempty paint"
                    | "Need exact geometry beyond an outer bound"
            ) {
            "visibility_bounds"
        } else {
            category(reason)
        };
        let mut info = json!({"kind":kind});
        if let Some((time, value, minimum)) = &self.sampled {
            info["sample"] = json!({"time":super::number::show(time), "value":enclosure(value),
                "selection":if *minimum {"smallest upper bound"} else {"largest lower bound"},
                "evidence":"sampled"});
        }
        let hint=match kind {
            "unsupported" if self.state.as_ref().is_some_and(|s|s["attribute"]=="composite") => Some("Use --visual --manifest <FILE> for a sampled comparison of these frames."),
            "numeric_precision" => Some("Numerical bounds straddle the limit."),
            "visibility_bounds" => Some("The clip or covering paint leaves uncertain coverage. Check a named point or a narrower time range."),
            "inconclusive_bounds" if self.state.is_some() => Some("The shape bound is inconclusive. No point was proved to exceed the limit."),
            "interval_limit"|"subdivision_depth" if self.symbolic>0 =>
                Some("The relative motion bound straddles the limit. Check the sampled time and whether both anchors share the same transform and key times."),
            "interval_limit"|"subdivision_depth" if self.objects.len()>1 =>
                Some("The enclosures still overlap. Try a narrower interval or name the relevant contours separately."),
            "interval_limit"|"subdivision_depth" if !self.objects.is_empty() =>
                Some("The enclosure still straddles the limit. Inspect this interval or check a smaller subtree."),
            "step_limit" => Some("Check a smaller subtree or increase --max-verification-steps."),
            _=>None
        };
        if let Some(h) = hint {
            info["hint"] = json!(h);
        }
        if !self.objects.is_empty() {
            info["objects"] = json!(self.objects);
        }
        if let Some(element) = &self.blocked_element {
            info["blocked_element"] = json!(element);
            if !self.local_objects.is_empty() {
                info["local_objects"] = json!(self.local_objects)
            }
        }
        if let Some((span, depth)) = &self.span {
            info["interval"] = enclosure(span);
            info["depth"] = json!(depth);
            info["max_depth"] = json!(MAX_SUBDIVISION);
        }
        if let Some(state) = &self.state {
            info["comparison"] = state.clone();
        } else if let Some((left, op, right)) = &self.comparison {
            info["comparison"] =
                json!({"left":enclosure(left),"operator":op,"right":enclosure(right)});
        }
        if self.intervals > 0 || !self.objects.is_empty() {
            info["intervals"] = json!(self.intervals);
            info["probes"] = json!(self.probes);
            info["motion_steps"] =
                json!({"chain":self.chain,"symbolic":self.symbolic,"bounds":self.bounds});
        }
        info
    }
}

pub(super) fn usage(info: &mut Json, limit: usize, remaining: usize, claim_steps: usize) {
    info["steps"] = json!({"claim":claim_steps,"pass":limit-remaining,"limit":(limit!=usize::MAX).then_some(limit)});
}

pub(super) fn summary(d: &Json) -> String {
    let mut msg = String::new();
    if let Some(ids) = d["objects"].as_array() {
        msg.push_str(&format!(
            "\n  objects {}",
            ids.iter()
                .filter_map(Json::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if let Some(element) = d["blocked_element"].as_str() {
        msg.push_str(&format!("\n  blocked at {element}"));
        if let Some(ids) = d["local_objects"].as_array() {
            let targets = ids
                .iter()
                .filter_map(Json::as_str)
                .map(|id| {
                    if crate::syntax::is_identifier(id) {
                        format!("@{id}")
                    } else {
                        format!("@({})", json!(id))
                    }
                })
                .collect::<Vec<_>>();
            msg.push_str(&format!(
                "\n  candidate subtrees for separate checks: {} (whole claim still unknown)",
                targets.join(", ")
            ));
        }
    }
    if let Some(t) = d["interval"]["display"].as_str() {
        msg.push_str(&format!(
            "\n  time {t} s, depth {}/{}",
            d["depth"], d["max_depth"]
        ));
    }
    let c = &d["comparison"];
    if let (Some(l), Some(op), Some(r)) = (
        c["left"]["display"].as_str(),
        c["operator"].as_str(),
        c["right"]["display"].as_str(),
    ) {
        msg.push_str(&format!("\n  bounds {l} {op} {r}"));
    }
    let sample = &d["sample"];
    if let (Some(t), Some(value), Some(which)) = (
        sample["time"].as_str(),
        sample["value"]["display"].as_str(),
        sample["selection"].as_str(),
    ) {
        msg.push_str(&format!(
            "\n  sampled {value} at {t} s ({which}, not a witness)"
        ));
    }
    if let Some(pair) = c["display"].as_str() {
        msg.push_str(&format!("\n  {pair}"));
    }
    if let Some(hint) = d["hint"].as_str() {
        msg.push_str(&format!("\n  {hint}"));
    }
    let steps = &d["steps"];
    msg.push_str(&format!(
        "\n  proof steps {} for this claim, {} in pass",
        steps["claim"], steps["pass"]
    ));
    if let Some(n) = steps["limit"].as_u64() {
        msg.push_str(&format!(" (limit {n})"));
    }
    msg
}
