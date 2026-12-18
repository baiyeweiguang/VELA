use super::*;
use crate::Options;

fn compile(source: &str) -> Result<String> {
    let bytes = Vm::new(Options::default()).compile(source)?;
    Ok(String::from_utf8(bytes).unwrap())
}

#[test]
fn winning_field_locations() {
    for (fields, invalid) in [
        ("near=1 far=2 near=3", "near=3"),
        ("near=1 far=2 far=.5", "far=.5"),
        ("fy=50 fx=40 ...({fx:0})", "{fx:0}"),
        ("orbit=30 dur=1s dur=0s", "dur=0s"),
        ("orbit=30 samples=10 samples=0", "samples=0"),
        ("orbit=30 repeatCount=1 repeatCount=.5", "repeatCount=.5"),
        ("light=\"1 2 3\" ambient=.2 ambient=-1", "ambient=-1"),
    ] {
        let source = format!("!vela 0.5; svg {{ !space3d {fields} {{}} }}");
        let error = compile(&source).unwrap_err();
        assert_eq!(error.code, "E_3D", "{source}");
        assert_eq!(error.at, source.find(invalid).unwrap(), "{source}");
    }
}

#[test]
fn failed_scene_discards_audio_but_keeps_sample_charges() {
    let source =
        "!vela 0.5; svg { !space3d { plane 0 0 0 1 1 { !sound 1ms $(s=>.1); } circle 0 0 0 -1; } }";
    let mut vm = Vm::new(Options::default());
    assert_eq!(vm.compile(source).unwrap_err().code, "E_3D");
    assert!(vm.audio.events.is_empty());
    assert_eq!(vm.audio.sample_calls, 48);
}

#[test]
fn panel_artwork_is_published_with_the_scene() {
    let source = r#"!vela 0.5; svg {
        !space3d { !camera 0 0 10; !intrinsic 40 40 30 30;
            plane 0 0 0 1 1 { rect 0 0 1 1 fill="url(#ink)"; }
        }
        defs { linearGradient id=ink; }
    }"#;
    let mut vm = Vm::new(Options {
        steps: true,
        ..Options::default()
    });
    vm.compile(source).unwrap();
    let first = vm.events.iter().find(|e| e["kind"] == "node").unwrap();
    assert_eq!(first["name"], "!space3d");
    assert_eq!(first["pending"], serde_json::json!(["ink"]));
}

#[test]
fn accumulated_camera_and_svg_namespace() {
    let source = r#"!vela 0.5; s:svg xmlns:s="http://www.w3.org/2000/svg" {
        !space3d { !camera 0 0 10; !intrinsic 100 120 50 50; line -1 1 0 1 1 0; }
        !space3d { !camera 0 0 5; line -1 1 0 1 1 0; }
    }"#;
    let svg = compile(source).unwrap();
    assert!(svg.contains(r#"x1="40" y1="38" x2="60" y2="38""#));
    assert!(svg.contains(r#"x1="30" y1="26" x2="70" y2="26""#));
    assert_eq!(
        svg.matches(r#" xmlns="http://www.w3.org/2000/svg""#)
            .count(),
        2
    );
}

#[test]
fn callback_error_reports_authored_frame() {
    let source =
        r#"!vela 0.5; svg { !space3d samples=4 eye=$((t,i)=>[0,0,i===2?0:10]) { point 0 0 0; } }"#;
    let error = compile(source).unwrap_err();
    assert_eq!(error.code, "E_3D");
    assert_eq!(error.frame, Some(2));
    assert_eq!(error.details["keyframe_count"], 5);
    assert_eq!(error.details["keyframe_time"], 0.5);
}

#[test]
fn composition_and_exact_determinant() {
    let source = r#"!vela 0.5; svg { !space3d { !camera 0 0 10; !intrinsic 100 100 50 50;
        g transform="translate(1 2 0)" { line 0 0 0 1 0 0 transform="scale(2)"; }
    } }"#;
    assert!(compile(source)
        .unwrap()
        .contains(r#"x1="60" y1="30" x2="80" y2="30""#));
    let singular = source.replace("scale(2)", "matrix3d(1 1 1 0 2 2 2 0 0 0 1 0 0 0 0 1)");
    assert!(compile(&singular)
        .unwrap_err()
        .message
        .contains("invertible"));
    let near = singular.replace("2 2 2 0", "2 2.0000000000000004 2 0");
    assert!(compile(&near).is_ok());
}
