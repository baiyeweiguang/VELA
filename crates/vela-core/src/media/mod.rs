//! Media export consumes completed SVG and interleaved float32 PCM. No
//! exporter re-evaluates user code or re-samples the source program.
mod player;
pub mod xml;
pub use xml::{import_svg, read_xml};

use crate::{
    svg::{clock_seconds, seconds, SVG},
    Attrs, Error, Limits, Node, Result,
};
use num_bigint::BigInt;
use num_traits::ToPrimitive;
use serde_json::{json, Value as Json};

fn animation_end(attrs: &Attrs) -> Option<f64> {
    if attrs.contains_key("min") || attrs.contains_key("max") {
        return None;
    }
    let attr = |key: &str, default: &'static str| attrs.get(key).map_or(default, |v| v.trim());
    let begin = clock_seconds(attr("begin", "0"), true)?;
    let end = clock_seconds(attr("end", "indefinite"), true)?;
    let dur = clock_seconds(attr("dur", "indefinite"), false)?;
    let repeat = clock_seconds(attr("repeatDur", "indefinite"), false)?;
    if !begin.is_finite() || dur <= 0.0 || repeat <= 0.0 {
        return None;
    }
    let count = match attr(
        "repeatCount",
        if attrs.contains_key("repeatDur") {
            "indefinite"
        } else {
            "1"
        },
    ) {
        "indefinite" => f64::INFINITY,
        s => s
            .parse::<f64>()
            .ok()
            .filter(|x| *x > 0.0 && x.is_finite())?,
    };
    Some(end.min(begin + (dur * count).min(repeat)).max(0.0))
}
fn motion(text: &str) -> bool {
    let s = text.to_ascii_lowercase();
    ["animation", "transition", "@keyframes", "@import", "\\"]
        .iter()
        .any(|w| s.contains(w))
}

/// Conservative timing of the final tree, including generated animation.
pub fn timing(nodes: &[Node]) -> Json {
    let mut stack: Vec<_> = nodes.iter().collect();
    let mut latest: Option<f64> = None;
    let unknown = || json!({"kind":"unknown","end":null});
    while let Some(node) = stack.pop() {
        if !node.is_element() {
            if node.name == "!raw-svg" || node.name == "!pi" && node.target == "xml-stylesheet" {
                return unknown();
            }
            continue;
        }
        let tag = node.local();
        if node.namespace != SVG
            || matches!(tag, "script" | "foreignObject" | "discard")
            || node
                .attrs
                .keys()
                .any(|k| k.to_ascii_lowercase().starts_with("on"))
            || node.attrs.get("style").is_some_and(|v| motion(v))
        {
            return unknown();
        }
        if tag == "style" {
            let css = node
                .children
                .iter()
                .filter(|n| !n.is_element())
                .map(|n| n.value.as_str())
                .collect::<String>();
            if motion(&css) {
                return unknown();
            }
        }
        if matches!(
            tag,
            "animate" | "animateTransform" | "animateMotion" | "animateColor" | "set"
        ) {
            let Some(end) = animation_end(&node.attrs) else {
                return unknown();
            };
            latest = Some(latest.unwrap_or_default().max(end));
        }
        stack.extend(&node.children);
    }
    match latest {
        None => json!({"kind":"static","end":null}),
        Some(v) if v.is_infinite() => json!({"kind":"indefinite","end":null}),
        Some(v) => json!({"kind":"finite","end":v}),
    }
}
fn export_error(message: impl Into<String>) -> Error {
    Error::new(0, "E_EXPORT_TIME", message)
}
fn budget(limits: &Limits, metric: &str, n: usize) -> Result<()> {
    let limit = limits.get(metric).unwrap_or(0);
    if n <= limit {
        return Ok(());
    }
    let option = format!("--max-{}", metric.replace('_', "-"));
    let mut e = Error::new(
        0,
        "E_BUDGET",
        format!("Budget exceeded for {metric}, used {n}, limit {limit} ({option})"),
    );
    e.details.insert(
        "budget".into(),
        json!({"metric":metric,"used":n,"limit":limit,"option":option}),
    );
    Err(e)
}
fn valid(t: f64, name: &str) -> Result<f64> {
    if !(0.0..=3.4e38).contains(&t) {
        return Err(export_error(format!(
            "{name} must be a finite nonnegative time in seconds"
        )));
    }
    Ok(t)
}

struct Clip<'a> {
    start: f64,
    duration: Option<f64>,
    frames: usize,
    rate: Option<usize>,
    pcm: &'a [u8],
    diagnostics: Vec<String>,
}

impl<'a> Clip<'a> {
    fn select(
        pcm: &'a [u8],
        rate: usize,
        visual: &Json,
        limits: &Limits,
        format: &str,
        start: f64,
        duration: Option<f64>,
    ) -> Result<Self> {
        if pcm.len() % 8 != 0 || !matches!(rate, 44_100 | 48_000) {
            return Err(export_error(
                "Expected stereo float32 PCM at 44100 or 48000 Hz",
            ));
        }
        valid(start, "start")?;
        let frames = pcm.len() / 8;
        let mut end = frames as f64 / rate as f64;
        let known = matches!(visual["kind"].as_str(), Some("static" | "finite"));
        let length = known.then(|| end.max(visual["end"].as_f64().unwrap_or_default()));
        let mut clip = Self {
            start,
            duration: length,
            frames,
            rate: (!pcm.is_empty()).then_some(rate),
            pcm,
            diagnostics: vec![],
        };
        if format == "assets" {
            if start != 0.0 || duration.is_some() {
                return Err(export_error(
                    "The assets format exports the entire work. Omit --start and --duration",
                ));
            }
            return Ok(clip);
        }
        if let Some(t) = duration {
            valid(t, "duration")?;
            end = valid(start + t, "start + duration")?;
        } else if format == "wav" {
            if frames == 0 {
                return Err(export_error(
                    "Specify duration to export a silent WAV from a work without audio",
                ));
            }
        } else {
            end = length.ok_or_else(|| {
                export_error(format!(
                    "Specify duration to export an animation with infinite or unknown length to {}",
                    format.to_ascii_uppercase()
                ))
            })?;
            valid(end, "end")?;
            if end == 0.0 && frames == 0 && visual["kind"] == "static" {
                if format == "mp4" {
                    return Err(export_error(
                        "Specify --duration to export a static image to MP4",
                    ));
                }
                return Ok(clip);
            }
        }
        if end <= start {
            return Err(export_error("Export duration must be positive"));
        }
        if pcm.is_empty() && format != "wav" {
            clip.duration = Some(duration.unwrap_or(end - start));
            return Ok(clip);
        }
        if end * rate as f64 >= 9007199254740992.0 {
            return Err(export_error(
                "Export time exceeds the exact sample frame range",
            ));
        }
        let first_time = seconds(start);
        let last_time = duration.map_or_else(|| seconds(end), |len| &first_time + seconds(len));
        let frame = |t: num_rational::BigRational| {
            ((t * BigInt::from(rate)).to_f64().unwrap_or(f64::INFINITY) + 0.5).floor() as usize
        };
        let first = frame(first_time);
        let last = frame(last_time);
        let count = last.saturating_sub(first);
        if count == 0 {
            return Err(export_error(
                "The export interval is shorter than one audio frame",
            ));
        }
        budget(limits, "audio_frames", count)?;
        clip.frames = count;
        clip.rate = Some(rate);
        clip.duration = Some(count as f64 / rate as f64);
        clip.pcm = &pcm[first.min(frames) * 8..last.min(frames) * 8];
        if last < frames {
            clip.diagnostics
                .push(format!("Trimmed {} trailing frames", frames - last))
        }
        if clip.pcm.len() / 8 < count {
            clip.diagnostics.push(format!(
                "Padded the end with {} silent frames",
                count - clip.pcm.len() / 8
            ))
        }
        Ok(clip)
    }
}

fn wave(
    pcm: &[u8],
    frames: usize,
    rate: usize,
    limits: &Limits,
    other: usize,
    mut cache: Option<&mut crate::Vm>,
) -> Result<Vec<u8>> {
    let size = frames.saturating_mul(4);
    budget(
        limits,
        "export_bytes",
        size.saturating_add(44).saturating_add(other),
    )?;
    if size > u32::MAX as usize - 36 {
        return Err(Error::new(0, "E_BUDGET", "WAV exceeds the RIFF size limit"));
    }
    let mut out = Vec::with_capacity(44 + size);
    out.extend(b"RIFF");
    out.extend((36 + size as u32).to_le_bytes());
    out.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    out.extend((rate as u32).to_le_bytes());
    out.extend((4 * rate as u32).to_le_bytes());
    out.extend(b"\x04\0\x10\0data");
    out.extend((size as u32).to_le_bytes());
    // The signed 16-bit conversion is independent of the absolute offset
    // and rate. Reuse the same block when only another track has changed.
    for chunk in pcm.chunks(65536) {
        if let Some(vm) = cache.as_deref_mut() {
            if let Some(bytes) = crate::incremental::product_get(vm, "wav", chunk) {
                if bytes.len() == chunk.len() / 2 {
                    out.extend_from_slice(&bytes);
                    continue;
                }
            }
        }
        let start = out.len();
        for bytes in chunk.chunks_exact(4) {
            let sample = f32::from_le_bytes(bytes.try_into().unwrap()) as f64;
            let value = (sample * 32768.0 + 0.5).floor() as i16;
            out.extend(value.to_le_bytes());
        }
        if let Some(vm) = cache.as_deref_mut() {
            crate::incremental::product_put(vm, "wav", chunk, out[start..].to_owned());
        }
    }
    out.resize(44 + size, 0);
    Ok(out)
}

pub fn wav(pcm: &[u8], rate: usize) -> Result<Vec<u8>> {
    if pcm.len() % 8 != 0 || !matches!(rate, 44_100 | 48_000) {
        return Err(export_error(
            "Expected stereo float32 PCM at 44100 or 48000 Hz",
        ));
    }
    wave(pcm, pcm.len() / 8, rate, &Limits::default(), 0, None)
}

/// Prepare a seekable, self-contained movie without launching a browser in the core.
/// Source times are shared with WAV and HTML. One frame per instant in [start,end).
pub fn prepare_video(
    vm: &crate::Vm,
    svg: &[u8],
    visual: &Json,
    start: f64,
    duration: Option<f64>,
    fps: u16,
) -> Result<(Vec<u8>, Json)> {
    if !(1..=240).contains(&fps) {
        return Err(export_error("Expected 1 to 240 frames per second"));
    }
    let (width, height) = player::validate(svg)?;
    let rate = vm.options.sample_rate;
    let clip = Clip::select(
        &vm.audio.pcm,
        rate,
        visual,
        &vm.limits,
        "mp4",
        start,
        duration,
    )?;
    let length = clip.duration.unwrap();
    let frames = if clip.rate.is_some() {
        (clip.frames as u128 * fps as u128).div_ceil(rate as u128)
    } else {
        (seconds(length) * BigInt::from(fps))
            .ceil()
            .to_integer()
            .to_u128()
            .unwrap_or(u128::MAX)
    };
    if frames == 0 || frames > 72000 || start as f32 == (start + 1. / fps as f64) as f32 {
        return Err(export_error("Use a shorter MP4 interval (at most 72000 frames) and a start within SVG clock precision"));
    }
    let wav = if clip.rate.is_some() {
        wave(clip.pcm, clip.frames, rate, &vm.limits, 0, None)?
    } else {
        vec![]
    };
    let info = json!({"format":"mp4","files":{},"start":start,"duration":length,"requested_duration":duration,
        "audio_frames":clip.frames,"sample_rate":clip.rate,"diagnostics":clip.diagnostics,
        "fps":fps,"video_frames":frames as usize,"width":width,"height":height,
        "encoded_width":width.next_multiple_of(2),"encoded_height":height.next_multiple_of(2)});
    Ok((wav, info))
}

/// Return WAV or HTML bytes and the export report. In assets mode the
/// caller retains the original SVG and receives its optional WAV sidecar.
#[allow(clippy::too_many_arguments)]
pub fn encode(
    svg: &[u8],
    pcm: &[u8],
    rate: usize,
    visual: &Json,
    limits: &Limits,
    format: &str,
    start: f64,
    duration: Option<f64>,
) -> Result<(Vec<u8>, Json)> {
    encode_inner(
        svg, pcm, rate, visual, limits, format, start, duration, None,
    )
}

/// Only a full project build may publish reusable PCM16 chunks.
pub fn encode_assets(vm: &mut crate::Vm, svg: &[u8], visual: &Json) -> Result<(Vec<u8>, Json)> {
    let pcm = std::mem::take(&mut vm.audio.pcm);
    let limits = vm.limits.clone();
    let rate = vm.options.sample_rate;
    let result = encode_inner(
        svg,
        &pcm,
        rate,
        visual,
        &limits,
        "assets",
        0.,
        None,
        Some(vm),
    );
    vm.audio.pcm = pcm;
    result
}

#[allow(clippy::too_many_arguments)]
fn encode_inner(
    svg: &[u8],
    pcm: &[u8],
    rate: usize,
    visual: &Json,
    limits: &Limits,
    format: &str,
    start: f64,
    duration: Option<f64>,
    cache: Option<&mut crate::Vm>,
) -> Result<(Vec<u8>, Json)> {
    let size = if format == "html" {
        Some(player::validate(svg)?)
    } else {
        None
    };
    let clip = Clip::select(pcm, rate, visual, limits, format, start, duration)?;
    let bytes = match format {
        "assets" if pcm.is_empty() => {
            budget(limits, "export_bytes", svg.len())?;
            vec![]
        }
        "assets" | "wav" => wave(
            clip.pcm,
            clip.frames,
            rate,
            limits,
            if format == "assets" { svg.len() } else { 0 },
            cache,
        )?,
        "html" => player::html(svg, size.unwrap(), &clip, limits)?,
        _ => {
            return Err(Error::new(
                0,
                "E_EXPORT_UNSUPPORTED",
                "Export format must be assets, wav or html",
            ))
        }
    };
    let info = json!({"format":format,"files":{},"start":clip.start,"duration":clip.duration,"requested_duration":duration,
       "audio_frames":clip.frames,"sample_rate":clip.rate,"diagnostics":clip.diagnostics});
    Ok((bytes, info))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjacent_windows_share_one_sample_grid() {
        let mut pcm = Vec::new();
        for i in 0..4410 {
            let x = i as f32 / 5000.0;
            pcm.extend_from_slice(&x.to_le_bytes());
            pcm.extend_from_slice(&(-x).to_le_bytes());
        }
        let visual = json!({"kind":"static","end":null});
        let mut result = vec![];
        for (start, duration) in [(0., 0.004), (0.004, 0.051), (0.055, 0.045)] {
            let (wave, _) = encode(
                &[],
                &pcm,
                44100,
                &visual,
                &Limits::default(),
                "wav",
                start,
                Some(duration),
            )
            .unwrap();
            result.extend_from_slice(&wave[44..]);
        }
        assert_eq!(result, wav(&pcm, 44100).unwrap()[44..]);
    }

    #[test]
    fn xml_rejects_external_entities_and_keeps_literal_bodies() {
        let dtd = br#"<!DOCTYPE svg SYSTEM "missing"><svg xmlns="http://www.w3.org/2000/svg"/>"#;
        assert_eq!(read_xml(dtd).unwrap_err().code, "E_UNSUPPORTED");
        let source=br#"<svg xmlns="http://www.w3.org/2000/svg"><text>a &amp; b |}</text><script><![CDATA[x < 3]]></script></svg>"#;
        let text = import_svg(source, true).unwrap();
        assert!(text.contains("{=|a & b |}|=}"), "{text}");
        assert_eq!(
            player::validate(source).unwrap_err().code,
            "E_EXPORT_UNSUPPORTED"
        );
    }

    #[test]
    fn timing_uses_the_final_animation_and_interactive_bounds() {
        for (begin, end) in [(".75s", Some(2.25)), ("click", None)] {
            let svg = format!(
                r#"<svg xmlns="{SVG}"><animate attributeName="x" begin="{begin}" dur="500ms" repeatCount="3"/></svg>"#
            );
            let result = timing(&read_xml(svg.as_bytes()).unwrap());
            assert_eq!(result["end"], json!(end));
            assert_eq!(
                result["kind"],
                if end.is_some() { "finite" } else { "unknown" }
            );
        }
    }
}
