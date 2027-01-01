//! The offline player receives only numeric settings and base64 payloads.
//! Playback executes a fixed script protected by a digest and an isolated iframe.
use super::export::{budget, Clip};
use crate::{host::Limits, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::json;
use sha2::{Digest, Sha256};
const SCRIPT: &str = include_str!("player.js");
const SHELL: &str = include_str!("shell.html");

pub(super) fn html(
    svg: &[u8],
    size: (u32, u32),
    clip: &Clip<'_>,
    limits: &Limits,
) -> Result<Vec<u8>> {
    let mono = clip.pcm.chunks_exact(8).all(|p| p[..4] == p[4..]);
    let config = json!({"width":size.0,"height":size.1,"start":clip.start,"duration":clip.duration_seconds(),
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
