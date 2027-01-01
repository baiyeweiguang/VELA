//! Resolve event-free SMIL timing and arc-length motion once per document.
use super::*;
use crate::{model::Path2D, Node as Element};
use std::collections::HashMap;
type Ids<'a> = HashMap<&'a str, &'a Element>;

fn begin(n: &Element, ids: &Ids<'_>, at: usize, depth: u8) -> Result<Option<f64>> {
    let source = get(n, "begin", "0");
    let fail = || unsupported(at, format!("Unresolved SMIL begin time {source}"));
    if let Some(t) = crate::svg::clock_seconds(source, true) {
        return Ok(t.is_finite().then_some(t));
    }
    if depth >= 32 {
        return Err(fail());
    }
    // Native samples have no DOM event stream. An untriggered event never
    // activates its track or any dependent syncbase.
    let (id, event) = source.split_once('.').unwrap_or(("", source));
    if matches!(
        event,
        "click" | "mousedown" | "mouseup" | "mouseover" | "mouseout" | "focusin" | "focusout"
    ) {
        return Ok(None);
    }
    let base = ids.get(id).ok_or_else(fail)?;
    let (end, offset) = if let Some(s) = event.strip_prefix("end") {
        (true, s)
    } else {
        (false, event.strip_prefix("begin").ok_or_else(fail)?)
    };
    let offset = match offset.trim() {
        "" => 0.,
        s if s.starts_with(['+', '-']) => crate::svg::clock_seconds(s, true).ok_or_else(fail)?,
        _ => return Err(fail()),
    };
    let Some(start) = begin(base, ids, at, depth + 1)? else {
        return Ok(None);
    };
    let duration = if end {
        let d =
            crate::svg::clock_seconds(get(base, "dur", "indefinite"), false).ok_or_else(fail)?;
        let repeat = match get(base, "repeatCount", "1") {
            "indefinite" => return Ok(None),
            value => value.parse::<f64>().map_err(|_| fail())?,
        };
        d * repeat
    } else {
        0.
    };
    let t = start + duration + offset;
    Ok(t.is_finite().then_some(t))
}

impl Track {
    pub(in crate::scene) fn in_document(
        vm: &mut Execution,
        n: &Element,
        at: usize,
        ids: &Ids<'_>,
    ) -> Result<Option<Self>> {
        let Some(start) = begin(n, ids, at, 0)? else {
            return Ok(None);
        };
        let rows = match n.local() {
            "set" => {
                let key = get(n, "attributeName", "");
                let value = get(n, "to", "");
                if value.is_empty()
                    || !matches!(
                        key,
                        "fill"
                            | "color"
                            | "stroke"
                            | "opacity"
                            | "display"
                            | "visibility"
                            | "transform"
                            | "stroke-width"
                            | "fill-opacity"
                            | "stroke-opacity"
                            | "x"
                            | "y"
                            | "width"
                            | "height"
                            | "cx"
                            | "cy"
                            | "rx"
                            | "ry"
                            | "r"
                            | "d"
                            | "font-size"
                            | "stop-color"
                            | "stop-opacity"
                    )
                {
                    return Err(unsupported(
                        at,
                        format!("Unsupported or empty <set> target {key}"),
                    ));
                }
                Some(Rows::Set(key.into(), value.into()))
            }
            "animateMotion" => Some(Rows::Motion(Box::new(Motion::parse(vm, n, at, ids)?))),
            _ => None,
        };
        Self::build(n, at, 0, start, rows).map(Some)
    }
}
pub(super) struct Motion {
    path: Path2D,
    angle: f64,
    auto: bool,
    pub(super) fractions: Vec<f64>,
}
impl Motion {
    fn parse(vm: &mut Execution, n: &Element, at: usize, ids: &Ids<'_>) -> Result<Self> {
        let data = if let Some(reference) = n.children.iter().find(|e| e.local() == "mpath") {
            let href = get(reference, "href", get(reference, "xlink:href", ""));
            let path = href
                .strip_prefix('#')
                .and_then(|id| ids.get(id))
                .filter(|v| v.local() == "path")
                .ok_or_else(|| unsupported(at, "<mpath> must reference a local path"))?;
            get(path, "d", "")
        } else {
            get(n, "path", "")
        };
        if data.is_empty() {
            return Err(unsupported(
                at,
                "animateMotion requires a path or local mpath",
            ));
        }
        let path = Path2D::parse(vm, data, at).map_err(|e| Error::new(&e.code, e.message, at))?;
        let (angle, auto) = match get(n, "rotate", "0") {
            "auto" => (0., true),
            "auto-reverse" => (180., true),
            s => (
                s.parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .ok_or_else(|| unsupported(at, "Invalid animateMotion rotate"))?,
                false,
            ),
        };
        let fractions = get(n, "keyPoints", "0;1")
            .split(';')
            .map(|s| {
                s.trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|t| (0.0..=1.0).contains(t))
                    .ok_or_else(|| unsupported(at, "Invalid animateMotion keyPoints"))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            path,
            angle,
            auto,
            fractions,
        })
    }
    pub(super) fn transform(&self, p: f64, at: usize) -> Result<String> {
        let length = self.path.total_length();
        let pos = |s| {
            self.path
                .point_at_length(s, at)
                .map_err(|e| Error::new(&e.code, e.message, at))
        };
        let s = length * p;
        let [x, y] = pos(s)?;
        let mut angle = self.angle;
        if self.auto {
            let [x0, y0] = pos(s - length * 1e-6)?;
            let [x1, y1] = pos(s + length * 1e-6)?;
            angle += libm::atan2(y1 - y0, x1 - x0).to_degrees();
        }
        Ok(format!("translate({x} {y}) rotate({angle})"))
    }
}
