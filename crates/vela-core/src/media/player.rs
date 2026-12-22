//! The offline player receives only numeric settings and base64 payloads.
//! Playback executes a fixed script protected by a digest and an isolated iframe.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use regex::Regex;
use sha2::{Digest, Sha256};
use std::sync::LazyLock;

const SCRIPT: &str = include_str!("player.js");
const SHELL: &str = include_str!("shell.html");

fn unsupported(feature: impl std::fmt::Display) -> Error {
    Error::new(
        0,
        "E_EXPORT_UNSUPPORTED",
        format!(
            "Synchronized playback does not support {feature}. Export the original assets instead"
        ),
    )
}
fn seekable(value: &str) -> bool {
    static SYNC: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[\w.:-]+\.(?:begin|end|repeat\(\d+\))\s*([+-].*)?$").unwrap()
    });
    let offset = SYNC
        .captures(value)
        .map(|s| s.get(1).map_or("0", |m| m.as_str()))
        .unwrap_or(value);
    clock_seconds(offset, true).is_some()
}
fn style(text: &str) -> Result<()> {
    static INTERACTIVE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i):(?:active|hover|focus|target)\b").unwrap());
    static CSS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)@import\b|image-set\s*\(|url\(\s*['"]?([^'"\s)]+)"#).unwrap()
    });
    if text.contains('\\') || INTERACTIVE.is_match(text) {
        return Err(unsupported("interactive styles or escaped CSS"));
    }
    for found in CSS.captures_iter(text) {
        let url = found.get(1).map_or("", |m| m.as_str());
        if !(url.starts_with('#')
            || url.starts_with("data:image/")
            || url.starts_with("data:font/"))
        {
            return Err(unsupported("external CSS resources"));
        }
    }
    Ok(())
}
fn viewport(root: &Node) -> Result<(u32, u32)> {
    let bad = || {
        Error::new(
            0,
            "E_EXPORT_UNSUPPORTED",
            "Cannot determine player dimensions",
        )
    };
    let dims = root
        .attrs
        .get("viewBox")
        .map(|v| {
            v.split(|c: char| c.is_whitespace() || c == ',')
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let (vw, vh): (f64, f64) = if dims.len() == 4 {
        (
            dims[2].parse().map_err(|_| bad())?,
            dims[3].parse().map_err(|_| bad())?,
        )
    } else {
        (300.0, 150.0)
    };
    if !vw.is_finite() || !vh.is_finite() || vw <= 0.0 || vh <= 0.0 {
        return Err(bad());
    }
    let px = |key: &str| {
        let v = root.attrs.get(key)?;
        let raw = v.strip_suffix("px").unwrap_or(v);
        if !raw.bytes().all(|c| c == b'.' || c.is_ascii_digit()) {
            return None;
        }
        raw.parse::<f64>().ok().filter(|&x| x > 0.0)
    };
    let (w, h) = match (px("width"), px("height")) {
        (Some(w), Some(h)) => (w, h),
        (Some(w), None) => (w, w * vh / vw),
        (None, Some(h)) => (h * vw / vh, h),
        _ => (vw, vh),
    };
    if !(1.0..=8192.0).contains(&w) || !(1.0..=8192.0).contains(&h) || w * h > 16_777_216.0 {
        return Err(bad());
    }
    Ok((w.round_ties_even() as u32, h.round_ties_even() as u32))
}
pub(super) fn validate(svg: &[u8]) -> Result<(u32, u32)> {
    let nodes = read_xml(svg).map_err(|_| unsupported("invalid SVG"))?;
    let root = nodes
        .iter()
        .find(|n| n.is_element())
        .ok_or_else(|| unsupported("a non-SVG root element"))?;
    let mut pending: Vec<_> = nodes.iter().collect();
    while let Some(node) = pending.pop() {
        if !node.is_element() {
            if node.name == "!pi" && node.target == "xml-stylesheet" {
                return Err(unsupported("external stylesheets"));
            }
            continue;
        }
        if node.namespace != SVG {
            return Err(unsupported("elements from other namespaces"));
        }
        let tag = node.local();
        if matches!(
            tag.to_ascii_lowercase().as_str(),
            "script" | "foreignobject" | "iframe" | "audio" | "video" | "a"
        ) {
            return Err(unsupported(format!("the {tag} element")));
        }
        if tag == "style" {
            style(
                &node
                    .children
                    .iter()
                    .map(|c| c.value.as_str())
                    .collect::<String>(),
            )?
        }
        for (key, value) in &node.attrs {
            if key == "xmlns" || key.starts_with("xmlns:") {
                continue;
            }
            let name = key.rsplit(':').next().unwrap().to_ascii_lowercase();
            if name.starts_with("on") || name == "base" {
                return Err(unsupported(format!("the {name} attribute")));
            }
            if matches!(name.as_str(), "src" | "href") {
                if value.starts_with('#')
                    || matches!(tag, "image" | "feImage") && value.starts_with("data:image/")
                {
                    continue;
                }
                return Err(unsupported("external resources"));
            }
            if name == "attributename" {
                let target = value
                    .rsplit(':')
                    .next()
                    .unwrap()
                    .trim()
                    .to_ascii_lowercase();
                if target.starts_with("on")
                    || matches!(target.as_str(), "src" | "href" | "base" | "style")
                {
                    return Err(unsupported(format!("animation of {value}")));
                }
            }
            if matches!(name.as_str(), "begin" | "end")
                && matches!(
                    tag,
                    "set" | "animate" | "animateColor" | "animateTransform" | "animateMotion"
                )
                && value.split(';').any(|s| !seekable(s.trim()))
            {
                return Err(unsupported("event-driven animation"));
            }
            if name == "style" || value.to_ascii_lowercase().contains("url(") {
                style(value)?
            }
        }
        pending.extend(&node.children);
    }
    viewport(root)
}

pub(super) fn html(
    svg: &[u8],
    size: (u32, u32),
    clip: &Clip<'_>,
    limits: &Limits,
) -> Result<Vec<u8>> {
    let mono = clip.pcm.chunks_exact(8).all(|p| p[..4] == p[4..]);
    let config = json!({"width":size.0,"height":size.1,"start":clip.start,"duration":clip.duration,
        "rate":clip.rate,"frames":clip.frames,"channels":if mono {1}else{2}});
    let shell = SHELL
        .replace(
            "@hash@",
            &STANDARD.encode(Sha256::digest(SCRIPT.as_bytes())),
        )
        .replace("@config@", &config.to_string());
    let (head, rest) = shell.split_once("@image@").unwrap();
    let (middle, tail) = rest.split_once("@pcm@").unwrap();
    let close = "</script>\n</html>\n";
    let size = head.len()
        + middle.len()
        + tail.len()
        + SCRIPT.len()
        + close.len()
        + 4 * svg.len().div_ceil(3)
        + 4 * (clip.pcm.len() / if mono { 2 } else { 1 }).div_ceil(3);
    budget(limits, "export_bytes", size)?;
    let mut text = String::with_capacity(size);
    text.push_str(head);
    STANDARD.encode_string(svg, &mut text);
    text.push_str(middle);
    if mono {
        let mut track = Vec::with_capacity(clip.pcm.len() / 2);
        for bytes in clip.pcm.chunks_exact(8) {
            track.extend_from_slice(&bytes[..4])
        }
        STANDARD.encode_string(track, &mut text);
    } else {
        STANDARD.encode_string(clip.pcm, &mut text)
    }
    text.push_str(tail);
    text.push_str(SCRIPT);
    text.push_str(close);
    Ok(text.into_bytes())
}
