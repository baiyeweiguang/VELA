//! Static SVG geometry, filter matrix and SMIL validation. Keep the attribute
//! and keyframe of a failure even when checking generated animation values.
use super::SVG;
use crate::{model::path_signature, Error, Node, Result};
use regex::Regex;
use std::sync::LazyLock;

const ANIMATION: &str = "E_SVG_ANIMATION";
const VALUE: &str = "E_SVG_VALUE";

#[derive(Clone, Copy)]
struct Attr<'a> {
    key: &'a str,
    text: &'a str,
    at: usize,
}
fn attr<'a>(node: &'a Node, key: &'a str) -> Attr<'a> {
    Attr {
        key,
        text: node.attrs.get(key).map_or("", String::as_str),
        at: node.offsets.get(key).copied().unwrap_or(node.at),
    }
}

impl Attr<'_> {
    fn problem(self, code: &str, reason: impl std::fmt::Display) -> Error {
        let mut error = Error::new(self.at, code, format!("{}: {reason}", self.key));
        error.details.insert("attribute".into(), self.key.into());
        error
    }
    fn at_offset(self, offset: usize, reason: impl std::fmt::Display) -> Error {
        let mut error = self.problem(VALUE, reason);
        error.details.insert("value_offset".into(), offset.into());
        error
    }
}

const NUMBER: &str = r"[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?";
static DECIMAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("^{NUMBER}")).unwrap());
static LENGTH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
    r"(?i)^({NUMBER})(?:%|px|pt|cm|mm|in|pc|Q|r?(?:em|ex|ch|cap|ic|lh)|(?:[sld]?v|cq)(?:w|h|i|b|min|max))?"
)).unwrap()
});
static CLOCK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([0-9]+(?:\.[0-9]*)?|\.[0-9]+)\s*(ms|s|min|h)?$").unwrap());
static COLON_CLOCK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:[0-9]{2,}:)?[0-5][0-9]:[0-5][0-9](?:\.[0-9]+)?$").unwrap());

fn number(text: &str) -> Option<f64> {
    let token = DECIMAL.find(text)?;
    if token.end() != text.len() {
        return None;
    }
    text.parse::<f64>().ok().filter(|x| x.is_finite())
}

fn parts(a: Attr<'_>) -> Result<Vec<&str>> {
    let mut fields: Vec<_> = a.text.split(';').collect();
    if fields.last().is_some_and(|s| s.trim().is_empty()) {
        fields.pop();
    }
    if fields.is_empty() || fields.iter().any(|p| p.trim().is_empty()) {
        return Err(a.problem(ANIMATION, "The sequence contains an empty entry"));
    }
    Ok(fields)
}

pub(crate) fn times(text: &str, mode: &str, at: usize) -> Result<Vec<f64>> {
    let a = Attr {
        key: "keyTimes",
        text,
        at,
    };
    let mut values = Vec::new();
    for (i, part) in parts(a)?.into_iter().enumerate() {
        let t = number(part.trim())
            .filter(|x| (0.0..=1.0).contains(x))
            .ok_or_else(|| a.problem(ANIMATION, format!("Entry {} must be in [0,1]", i + 1)))?;
        if (i == 0 && t != 0.) || values.last().is_some_and(|&prev| t < prev) {
            return Err(a.problem(
                ANIMATION,
                "The sequence must start at 0 and be nondecreasing",
            ));
        }
        values.push(t);
    }
    if matches!(mode, "linear" | "spline") && values.len() > 1 && values.last() != Some(&1.) {
        return Err(a.problem(ANIMATION, "Linear and spline animations must end at 1"));
    }
    Ok(values)
}

pub fn clock_seconds(text: &str, signed: bool) -> Option<f64> {
    if text == "indefinite" {
        return Some(f64::INFINITY);
    }
    let (sign, text) = if signed && text.starts_with(['+', '-']) {
        (
            if text.starts_with('-') { -1. } else { 1. },
            text[1..].trim(),
        )
    } else {
        (1., text)
    };
    let value = if let Some(parts) = CLOCK.captures(text) {
        let amount = parts[1].parse::<f64>().ok()?;
        match parts.get(2).map(|s| s.as_str()) {
            Some("ms") => amount / 1000.,
            Some("min") => amount * 60.,
            Some("h") => amount * 3600.,
            _ => amount,
        }
    } else if COLON_CLOCK.is_match(text) {
        let mut value = 0.;
        for part in text.split(':') {
            value = 60. * value + part.parse::<f64>().ok()?;
        }
        value
    } else {
        return None;
    };
    value.is_finite().then_some(sign * value)
}

pub(super) fn timing(key: &str, text: &str, at: usize, code: &str) -> Result<()> {
    let text = text.trim();
    let a = Attr { key, text, at };
    match key {
        "restart" if !matches!(text, "always" | "whenNotActive" | "never") => {
            Err(a.problem(code, "Expected always or whenNotActive or never"))
        }
        "fill" if !matches!(text, "freeze" | "remove") => {
            Err(a.problem(code, "Expected freeze or remove"))
        }
        _ if text == "indefinite" => Ok(()),
        "repeatCount" if !number(text).is_some_and(|x| x > 0.) => {
            Err(a.problem(code, "Expected a positive number or indefinite"))
        }
        "dur" if text == "media" => Ok(()),
        "dur" | "repeatDur" => {
            if CLOCK
                .captures(text)
                .is_some_and(|c| c[1].parse::<f64>().is_ok_and(|x| x > 0. && x.is_finite()))
                || (COLON_CLOCK.is_match(text) && text.bytes().any(|c| matches!(c, b'1'..=b'9')))
            {
                Ok(())
            } else {
                Err(a.problem(code, "Expected a positive SVG duration or indefinite"))
            }
        }
        _ => Ok(()),
    }
}

pub(crate) fn validate(node: &Node, parent: Option<&Node>, strict: bool) -> Result<()> {
    if node.namespace != SVG {
        return Ok(());
    }
    let tag = node.local();
    for key in node
        .attrs
        .keys()
        .filter(|k| !k.contains(':') && *k != "xmlns")
    {
        let a = attr(node, key);
        geometry(key, a.text, a, tag, None)?;
    }
    match tag {
        "animate" | "animateMotion" | "animateTransform" | "set" => animation(node, parent, strict),
        "feColorMatrix" => {
            if let Some(size) = color_size(node)? {
                if node.attrs.contains_key("values") {
                    let a = attr(node, "values");
                    numbers(a.text, a, &[size], false, false)?;
                }
            }
            Ok(())
        }
        "feConvolveMatrix" => {
            let (width, height) = kernel_order(node)?;
            if node.attrs.contains_key("kernelMatrix") {
                let a = attr(node, "kernelMatrix");
                if node
                    .kernel_shape
                    .is_some_and(|shape| shape != (width, height))
                {
                    return Err(a.problem(
                        VALUE,
                        format!("order requires {height} rows and {width} columns"),
                    ));
                }
                numbers(a.text, a, &[width.saturating_mul(height)], false, false)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

// SVG lists accept a comma, ASCII whitespace, or both. Points also permit
// a signed next coordinate to follow the previous one without a separator.
fn space(s: &str) -> &str {
    s.trim_start_matches([' ', '\t', '\r', '\n'])
}

fn numbers(
    text: &str,
    a: Attr<'_>,
    sizes: &[usize],
    lengths: bool,
    points: bool,
) -> Result<Vec<f64>> {
    let limit = sizes.iter().max().copied();
    let mut out = Vec::new();
    let mut rest = space(text);
    while !rest.is_empty() {
        let offset = text.len() - rest.len();
        if limit == Some(out.len()) {
            return Err(a.at_offset(offset, format!("Expected at most {} numbers", out.len())));
        }
        let parsed = if lengths {
            LENGTH
                .captures(rest)
                .and_then(|m| Some((m.get(0)?.end(), m.get(1)?.as_str())))
        } else {
            DECIMAL.find(rest).map(|m| (m.end(), m.as_str()))
        };
        let Some((end, n)) = parsed.and_then(|(end, s)| {
            s.parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .map(|n| (end, n))
        }) else {
            // Compute the code point position only on the error path.
            let i = text[..offset].chars().count();
            return Err(a.at_offset(
                i,
                format!("Expected a finite number at character {}", i + 1),
            ));
        };
        out.push(n);
        let tail = &rest[end..];
        rest = space(tail);
        if let Some(next) = rest.strip_prefix(',') {
            rest = space(next);
            if rest.is_empty() {
                return Err(a.problem(VALUE, "Unexpected trailing comma"));
            }
        } else if !rest.is_empty()
            && rest.len() == tail.len()
            && !(points && rest.starts_with(['+', '-']))
        {
            let i = text[..text.len() - rest.len()].chars().count();
            return Err(a.at_offset(i, "Separate numbers with whitespace or a comma"));
        }
    }
    if !sizes.is_empty() && !sizes.contains(&out.len()) {
        let expected = sizes
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(" or ");
        return Err(a.problem(
            VALUE,
            format!("Expected {expected} numeric values, got {}", out.len()),
        ));
    }
    Ok(out)
}

fn transform_sizes(name: &str) -> Option<&'static [usize]> {
    Some(match name {
        "translate" | "scale" => &[1, 2],
        "rotate" => &[1, 3],
        "skewX" | "skewY" => &[1],
        "matrix" => &[6],
        _ => return None,
    })
}

pub(crate) fn validate_transform(text: &str, at: usize) -> Result<()> {
    transform(
        text,
        Attr {
            key: "transform",
            text,
            at,
        },
    )
}

fn transform(text: &str, a: Attr<'_>) -> Result<()> {
    static FUNCTION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^([A-Za-z][A-Za-z0-9]*)\s*\(([^()]*)\)\s*").unwrap());
    if text == "none" {
        return Ok(());
    }
    let mut rest = text;
    while !rest.is_empty() {
        let pos = text.len() - rest.len();
        let parts = FUNCTION.captures(rest).ok_or_else(|| {
            a.problem(
                VALUE,
                format!(
                    "Expected a valid SVG transform at character {}",
                    text[..pos].chars().count() + 1
                ),
            )
        })?;
        let name = &parts[1];
        let sizes = transform_sizes(name).ok_or_else(|| {
            a.problem(
                VALUE,
                format!(
                    "Unsupported transform {} at character {}",
                    &name[..name.len().min(32)],
                    text[..pos].chars().count() + 1
                ),
            )
        })?;
        numbers(&parts[2], a, sizes, false, false)?;
        rest = &rest[parts[0].len()..];
        if let Some(next) = rest.strip_prefix(',') {
            rest = space(next);
        }
    }
    Ok(())
}

fn transform_field(key: &str) -> bool {
    matches!(key, "transform" | "gradientTransform" | "patternTransform")
}

fn length_field(key: &str) -> bool {
    matches!(
        key,
        "x" | "y"
            | "width"
            | "height"
            | "cx"
            | "cy"
            | "r"
            | "rx"
            | "ry"
            | "x1"
            | "x2"
            | "y1"
            | "y2"
            | "stroke-width"
            | "stroke-dashoffset"
            | "font-size"
    )
}

fn css_keyword(text: &str) -> bool {
    matches!(
        text,
        "inherit" | "initial" | "unset" | "revert" | "revert-layer"
    )
}

#[derive(PartialEq)]
pub(crate) enum Signature {
    Path(Vec<u8>),
    Points(usize),
}

pub(crate) fn sample_signature(node: &Node, key: &str, text: &str) -> Result<Option<Signature>> {
    geometry(key, text, attr(node, key), "animate", Some(node.local()))
}

fn geometry(
    key: &str,
    text: &str,
    a: Attr<'_>,
    tag: &str,
    target: Option<&str>,
) -> Result<Option<Signature>> {
    static CSS_FUNCTION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\b(?:var|calc|min|max|clamp|env|attr)\(").unwrap());
    let text = text.trim();
    let text_length = matches!(key, "x" | "y" | "dx" | "dy");
    let positions = matches!(tag, "text" | "tspan")
        || (matches!(tag, "animate" | "set") && matches!(target, None | Some("text" | "tspan")));
    if (key == "d" && matches!(tag, "path" | "animate" | "set" | "glyph" | "missing-glyph"))
        || (key == "path" && matches!(tag, "animateMotion" | "textPath"))
    {
        if text.is_empty() && matches!(tag, "animate" | "set") {
            return Err(a.problem("E_SVG_PATH", "The animation path cannot be empty"));
        }
        let signature = path_signature(text, a.at).map_err(|mut error| {
            if a.key != "d" {
                error.details.insert("attribute".into(), a.key.into());
                error.message = format!(
                    "{}: {}",
                    a.key,
                    error.message.strip_prefix("d: ").unwrap_or(&error.message)
                );
            }
            error
        })?;
        return Ok(Some(Signature::Path(signature)));
    }
    if key == "points" && matches!(tag, "polygon" | "polyline" | "animate" | "set") {
        let count = numbers(text, a, &[], false, true)?.len();
        if count % 2 != 0 {
            return Err(a.problem(VALUE, "Expected pairs of x and y coordinates"));
        }
        return Ok(Some(Signature::Points(count)));
    }
    if key == "viewBox" {
        let rect = numbers(text, a, &[4], false, false)?;
        if rect[2].min(rect[3]) < 0. {
            return Err(a.problem(VALUE, "viewBox width and height cannot be negative"));
        }
    } else if transform_field(key) {
        if !text.is_empty() && !css_keyword(text) && !text.starts_with("var(") {
            transform(text, a)?;
        }
    } else if key == "stroke-dasharray" || (positions && text_length) {
        if (key == "stroke-dasharray" && text == "none")
            || css_keyword(text)
            || CSS_FUNCTION.is_match(text)
        {
            return Ok(None);
        }
        let values = numbers(text, a, &[], true, false)?;
        if values.is_empty() || (key == "stroke-dasharray" && values.iter().any(|&v| v < 0.)) {
            return Err(a.problem(
                VALUE,
                "Expected a nonempty list of nonnegative dash lengths",
            ));
        }
    } else if key == "rotate" && positions {
        numbers(text, a, &[], false, false)?;
    } else if (length_field(key)
        || (matches!(
            tag,
            "rect"
                | "svg"
                | "image"
                | "use"
                | "foreignObject"
                | "ellipse"
                | "circle"
                | "line"
                | "animate"
                | "set"
                | "text"
                | "tspan"
        ) && text_length))
        && text != "auto"
        && !css_keyword(text)
        && !CSS_FUNCTION.is_match(text)
    {
        let value = LENGTH
            .captures(text)
            .filter(|c| c[0].len() == text.len())
            .and_then(|c| c[1].parse::<f64>().ok())
            .filter(|x| x.is_finite())
            .ok_or_else(|| a.problem(VALUE, format!("{key} requires a finite number or length")))?;
        if matches!(key, "width" | "height" | "r" | "rx" | "ry" | "stroke-width") && value < 0. {
            return Err(a.problem(VALUE, format!("{key} cannot be negative")));
        }
    }
    Ok(None)
}

fn kernel_order(node: &Node) -> Result<(usize, usize)> {
    if !node.attrs.contains_key("order") {
        return Ok((3, 3));
    }
    let a = attr(node, "order");
    let values = numbers(a.text, a, &[1, 2], false, false)?;
    if values.iter().any(|&n| n <= 0.) || a.text.contains(['.', 'E', 'e']) {
        return Err(a.problem(
            VALUE,
            "Kernel column and row counts must be positive integers",
        ));
    }
    Ok((values[0] as usize, values[values.len() - 1] as usize))
}

fn color_size(node: &Node) -> Result<Option<usize>> {
    match node.attrs.get("type").map_or("matrix", |v| v.trim()) {
        "matrix" => Ok(Some(20)),
        "saturate" | "hueRotate" => Ok(Some(1)),
        "luminanceToAlpha" => Ok(None),
        _ => Err(attr(node, "type").problem(VALUE, "Unknown feColorMatrix type")),
    }
}

fn animation(node: &Node, parent: Option<&Node>, strict: bool) -> Result<()> {
    let has = |key: &str| node.attrs.contains_key(key);
    let get = |key: &str| node.attrs.get(key).map(|v| v.trim());
    let tag = node.local();
    let motion = tag == "animateMotion";
    for key in node
        .attrs
        .keys()
        .filter(|k| !k.contains(':') && *k != "xmlns")
    {
        let a = attr(node, key);
        timing(key, a.text, a.at, ANIMATION)?;
    }
    let name = attr(node, "attributeName");
    let key = name.text.trim();
    if !motion && key.is_empty() {
        return Err(Error::new(
            node.at,
            ANIMATION,
            "Animation requires attributeName",
        ));
    }
    if strict && tag == "animate" && transform_field(key) {
        return Err(name.problem(
            ANIMATION,
            format!("Use animateTransform for reliable animation of {key}"),
        ));
    }
    let mode = get("calcMode").unwrap_or(if motion { "paced" } else { "linear" });
    if !matches!(mode, "discrete" | "linear" | "paced" | "spline") {
        return Err(attr(node, "calcMode").problem(ANIMATION, "Invalid interpolation mode"));
    }
    let transform = if tag == "animateTransform" {
        if !transform_field(key) {
            return Err(name.problem(ANIMATION, "animateTransform requires a transform attribute"));
        }
        let kind = get("type").unwrap_or("translate");
        Some(
            transform_sizes(kind)
                .filter(|_| kind != "matrix")
                .ok_or_else(|| {
                    attr(node, "type").problem(ANIMATION, "Unknown animateTransform type")
                })?,
        )
    } else {
        None
    };
    let key_times = attr(node, "keyTimes");
    let ticks = has("keyTimes")
        .then(|| times(key_times.text, mode, key_times.at))
        .transpose()?;
    let values = attr(node, "values");
    let frames = has("values").then(|| parts(values)).transpose()?;
    let mut n = frames.as_ref().map_or(2, Vec::len);
    if has("keyPoints") {
        let a = attr(node, "keyPoints");
        if !motion {
            return Err(a.problem(ANIMATION, "Only valid on animateMotion"));
        }
        let sequence = parts(a)?;
        if ticks.as_ref().map(Vec::len) != Some(sequence.len())
            || sequence
                .iter()
                .any(|p| !number(p.trim()).is_some_and(|v| (0.0..=1.0).contains(&v)))
        {
            return Err(a.problem(ANIMATION, "Expected one value in [0,1] per keyTimes entry"));
        }
        n = sequence.len();
    }
    if let Some(times) = &ticks {
        if mode != "paced" && times.len() != n {
            return Err(key_times.problem(
                ANIMATION,
                format!("Found {} entries for {n} keyframes", times.len()),
            ));
        }
    }
    if mode == "spline" {
        let a = attr(
            node,
            if has("keySplines") {
                "keySplines"
            } else {
                "calcMode"
            },
        );
        let splines = has("keySplines").then(|| parts(a)).transpose()?;
        let Some(splines) = splines.filter(|s| s.len() == n - 1) else {
            return Err(a.problem(ANIMATION, format!("Expected {} keySplines entries", n - 1)));
        };
        for text in splines {
            if numbers(text, a, &[4], false, false)?
                .iter()
                .any(|v| !(0.0..=1.0).contains(v))
            {
                return Err(a.problem(ANIMATION, "Control points must be in [0,1]"));
            }
        }
    }

    // Explicit targets may point forward. Only infer geometry and filter
    // dimensions from a parent when this animation acts directly on it.
    let parent = parent.filter(|p| {
        p.namespace == SVG
            && !node
                .attrs
                .keys()
                .any(|k| k.rsplit(':').next() == Some("href"))
    });
    let target = parent.map(Node::local);
    let matrix = match (target, key) {
        (Some("feColorMatrix"), "values") => color_size(parent.unwrap())?,
        (Some("feConvolveMatrix"), "kernelMatrix") => {
            let (w, h) = kernel_order(parent.unwrap())?;
            Some(w.saturating_mul(h))
        }
        _ => None,
    };
    let mut previous = None;
    let mut check = |i: usize, a: Attr<'_>, text: &str| -> Result<()> {
        if let Some(sizes) = transform {
            numbers(text, a, sizes, false, false).map_err(|mut e| {
                let hint = match get("type").unwrap_or("translate") {
                    "rotate" => "rotate expects [angle] or [angle,cx,cy]",
                    "scale" => "scale expects [s] or [sx,sy]",
                    "translate" => "translate expects [x] or [x,y]",
                    _ => "skew expects [angle]",
                };
                e.message = format!("{hint}. {}", e.message);
                e
            })?;
        } else if motion {
            numbers(text, a, &[2], false, false)?;
        } else if let Some(size) = matrix {
            numbers(text, a, &[size], false, false)?;
        } else {
            let signature = geometry(key, text, a, tag, target)?;
            // Repeated key times indicate an instantaneous cut, so adjacent
            // paths there can have different command sequences.
            let cut = ticks
                .as_ref()
                .is_some_and(|t| i > 0 && i < t.len() && t[i] == t[i - 1]);
            if matches!(key, "d" | "points")
                && previous.is_some()
                && mode != "discrete"
                && previous != signature
                && !cut
            {
                let reason = if key == "d" {
                    "Adjacent paths use different command sequences. Use discrete animation or match the path structures"
                } else {
                    "Adjacent point lists have different lengths. Use discrete animation or match the point counts"
                };
                return Err(a.problem(ANIMATION, reason));
            }
            previous = signature;
        }
        Ok(())
    };

    if let Some(frames) = frames {
        let count = frames.len();
        for (i, text) in frames.into_iter().enumerate() {
            check(i, values, text).map_err(|mut e| {
                e.frame = Some(i);
                e.details.insert("keyframe".into(), i.into());
                e.details.insert("keyframe_count".into(), count.into());
                e.message = format!("Keyframe {}/{count}: {}", i + 1, e.message);
                e
            })?;
        }
    } else {
        for (i, k) in ["from", "to", "by"]
            .into_iter()
            .filter(|k| has(k))
            .enumerate()
        {
            let a = attr(node, k);
            check(i, a, a.text)?;
        }
    }
    Ok(())
}

/// XML declarations on whole-document !raw-svg values describe the output
/// bytes. Reject unrepresentable characters rather than substituting entities.
pub fn encode_xml(text: String, at: usize) -> Result<Vec<u8>> {
    static DECLARATION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"^\u{feff}?<\?xml\s+[^?]*?\bencoding\s*=\s*['"]([A-Za-z][\w.-]*)['"]"#)
            .unwrap()
    });
    let Some(fields) = DECLARATION.captures(&text) else {
        return Ok(text.into_bytes());
    };
    let name = &fields[1];
    let label = name.to_ascii_lowercase().replace('_', "-");
    let error = |message: &str| {
        Error::new(
            at,
            "E_PARSE",
            format!("Cannot encode !raw-svg as {name} ({message})"),
        )
    };
    match label.as_str() {
        "utf-8" | "utf8" => Ok(text.into_bytes()),
        "ascii" | "us-ascii" if text.is_ascii() => Ok(text.into_bytes()),
        "ascii" | "us-ascii" => Err(error("non-ASCII character")),
        // WHATWG treats ISO-8859-1 as Windows-1252. The declaration here
        // refers to the actual XML encoding, including its C1 range.
        "iso-8859-1" | "iso8859-1" | "latin-1" | "latin1" => text
            .chars()
            .map(|c| u8::try_from(c).map_err(|_| error("character outside Latin-1")))
            .collect(),
        "utf-16" | "utf-16le" | "utf-16-le" | "utf-16be" | "utf-16-be" | "utf-32" | "utf-32le"
        | "utf-32-le" | "utf-32be" | "utf-32-be" => {
            let big = label.ends_with("be");
            let mut bytes = Vec::new();
            let bom = label.ends_with('6') || label.ends_with('2');
            if label.starts_with("utf-16") {
                if bom {
                    bytes.extend(0xfeff_u16.to_le_bytes());
                }
                for u in text.encode_utf16() {
                    bytes.extend(if big {
                        u.to_be_bytes()
                    } else {
                        u.to_le_bytes()
                    });
                }
            } else {
                if bom {
                    bytes.extend(0xfeff_u32.to_le_bytes());
                }
                for c in text.chars() {
                    let n = c as u32;
                    bytes.extend(if big {
                        n.to_be_bytes()
                    } else {
                        n.to_le_bytes()
                    });
                }
            }
            Ok(bytes)
        }
        _ => {
            let codec = encoding_rs::Encoding::for_label_no_replacement(label.as_bytes())
                .ok_or_else(|| error("unknown encoding"))?;
            let (encoded, _, lossy) = codec.encode(&text);
            if lossy {
                return Err(error("unrepresentable character"));
            }
            Ok(encoded.into_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_interpolation_rejects_changes_except_at_instantaneous_cuts() {
        let mut track = Node::new("animate", 31);
        for (key, value) in [
            ("attributeName", "d"),
            ("dur", "1s"),
            ("values", "M0 0H1;M0 0H2;M0 0V2;M0 0V3"),
            ("keyTimes", "0;.25;.5;1"),
        ] {
            track.attrs.insert(key.into(), value.into());
        }
        let error = validate(&track, None, true).unwrap_err();
        assert_eq!(error.code, ANIMATION);
        assert_eq!(error.details["keyframe"], 2);
        assert_eq!(error.details["keyframe_count"], 4);
        track.attrs.insert("keyTimes".into(), "0;.5;.5;1".into());
        validate(&track, None, true).unwrap();
    }

    #[test]
    fn filter_matrix_order_includes_source_offset() {
        let mut node = Node::new("feConvolveMatrix", 8);
        node.attrs.insert("order".into(), "3 2".into());
        node.attrs.insert("kernelMatrix".into(), "1 0 0 1".into());
        node.offsets.insert("kernelMatrix".into(), 24);
        let error = validate(&node, None, true).unwrap_err();
        assert_eq!(error.at, 24);
        assert_eq!(error.details["attribute"], "kernelMatrix");
        node.attrs
            .insert("kernelMatrix".into(), "1 0 0 0 1 0".into());
        validate(&node, None, true).unwrap();
    }

    #[test]
    fn clock_units_and_signed_offsets() {
        assert_eq!(clock_seconds("01:02:03.5", false), Some(3723.5));
        assert_eq!(clock_seconds("-250ms", true), Some(-0.25));
        assert_eq!(clock_seconds("01:60", true), None);
        assert_eq!(clock_seconds("-1s", false), None);
        assert_eq!(clock_seconds("indefinite", false), Some(f64::INFINITY));
    }

    #[test]
    fn xml_encoding_preserves_declared_byte_values() {
        let text = r#"<?xml version="1.0" encoding="ISO-8859-1"?><svg>café</svg>"#;
        let encoded = encode_xml(text.to_owned(), 9).unwrap();
        assert!(encoded.ends_with(b"caf\xe9</svg>"));
        let err = encode_xml(text.replace("café", "雪"), 9).unwrap_err();
        assert_eq!(err.at, 9);
        assert!(encode_xml(text.replace("ISO-8859-1", "unknown-a"), 9).is_err());
    }
}
