//! Media export consumes completed SVG and interleaved float32 PCM. No
//! exporter re-evaluates user code or re-samples the source program.
#[cfg(feature = "media")]
mod player;
#[cfg(feature = "media")]
pub use player::validate as validate_player;
pub mod xml;
pub use xml::{import_svg, read_xml};

use crate::{
    svg::{clock_seconds, SVG},
    Attrs, Node,
};

use serde_json::{json, Value as Json};

fn is_animation(tag: &str) -> bool {
    matches!(
        tag,
        "animate" | "animateTransform" | "animateMotion" | "animateColor" | "set"
    )
}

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
        if is_animation(tag) {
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

#[cfg(feature = "media")]
mod encode;
#[cfg(feature = "media")]
pub use encode::{prepare_native_video, VideoClip};
#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "media")]
    #[test]
    fn rational_host_window_keeps_half_frame_ties_and_never_exports_svg() {
        use crate::{audio::AudioBlocks, Execution, Options};
        use vela_stdlib::vector::Time;
        let src = r#"vela! 0.9; import {pcm as toPCM} from "std:audio"; svg! {
            circle! $(Math.sin(time)) 1 1;
            sound! $(toPCM('1s',(s,n)=>n===1?.25:0));
        }"#;
        let cache = AudioBlocks::default();
        let program = Execution::new(Options::default()).prepare(src).unwrap();
        for hit in [false, true] {
            let mut vm = Execution::new(Options::default());
            vm.budget.cancel = Some(Box::new(|| Ok(false)));
            let wav = vm
                .window_wav(
                    &program,
                    Time(1, 96000),
                    Time(2, 96000),
                    Some(cache.clone()),
                )
                .unwrap();
            assert_eq!(vm.audio.first_frame, 1);
            assert_eq!(vm.audio.reused_frames, usize::from(hit));
            assert_eq!(&wav[44..], &[0, 32, 0, 32]);
        }
    }

    #[cfg(feature = "media")]
    #[test]
    fn native_video_uses_the_requested_half_open_window_at_every_audio_rate() {
        for (rate, audio) in [(44100, false), (44100, true), (48000, true)] {
            let mut vm = crate::Execution::new(crate::Options {
                sample_rate: rate,
                ..Default::default()
            });
            if audio {
                vm.audio.pcm.resize(rate * 8, 0);
            }
            let visual = json!({"kind":"finite","end":0.8,"declared":true});
            // 125 ms is three frames at 24 fps. PCM rounding must neither
            // create a fourth frame nor hide it when the window extends.
            for (start, duration, fps, expected, span) in [
                (0., Some(0.124999), 24, 3, 0.124999),
                (0., Some(0.125), 24, 3, 0.125),
                (0., Some(0.125001), 24, 4, 0.125001),
                (0.125, Some(0.125001), 24, 4, 0.125001),
                (0.2, None, 10, 6, 0.6),
                (0., Some(0.000001), 24, 1, 0.000001),
            ] {
                let (wav, info) =
                    prepare_native_video(&vm, [16, 16], &visual, start, duration, fps).unwrap();
                assert_eq!(info.video_frames, expected, "{rate} {start} {duration:?}");
                assert_eq!(info.duration, Some(span));
                if !audio || span < 0.00001 {
                    assert!(wav.is_empty());
                    assert_eq!(info.audio_frames, 0);
                } else if start == 0. && span == 0.125 {
                    assert_eq!(info.audio_frames, if rate == 44100 { 5513 } else { 6000 });
                }
            }
        }
    }

    #[cfg(feature = "media")]
    #[test]
    fn native_video_uses_the_exact_audio_end_for_a_static_work() {
        let mut vm = crate::Execution::new(crate::Options::default());
        vm.audio.pcm.resize(3200 * 8, 0);
        let visual = json!({"kind":"static","end":null});
        let (_, info) = prepare_native_video(&vm, [16, 16], &visual, 0., None, 30).unwrap();
        assert_eq!(info.video_frames, 2);
        assert_eq!(info.audio_frames, 3200);
    }

    #[test]
    fn xml_rejects_external_entities_and_keeps_literal_bodies() {
        let dtd = br#"<!DOCTYPE svg SYSTEM "missing"><svg xmlns="http://www.w3.org/2000/svg"/>"#;
        assert_eq!(read_xml(dtd).unwrap_err().code, "E_UNSUPPORTED");
        let source=br#"<svg xmlns="http://www.w3.org/2000/svg"><text>a &amp; b |}</text><script><![CDATA[x < 3]]></script></svg>"#;
        let text = import_svg(source, true).unwrap();
        assert!(text.contains("{=|a & b |}|=}"), "{text}");
        #[cfg(feature = "media")]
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
