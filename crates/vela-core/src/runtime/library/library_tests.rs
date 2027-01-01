use super::*;
use crate::Options;

fn compile(source: &str) -> Result<String> {
    let bytes = Execution::new(Options::default()).compile(crate::Output::SVG, source)?;
    Ok(String::from_utf8(bytes).unwrap())
}

#[test]
fn winning_field_locations() {
    for (fields, invalid) in [
        ("near:1,far:2,near:3", "near:3"),
        ("near:1,far:2,far:.5", "far:.5"),
        ("fy:50,fx:40,...({fx:0})", "{fx:0}"),
        ("orbit:30,orbit:\"bad\"", "orbit:\"bad\""),
        ("light:\"1 2 3\",ambient:.2,ambient:-1", "ambient:-1"),
    ] {
        let source = format!(
            r#"vela! 0.9;import * as d from "std:3d";svg! {{d.scene! camera=$({{{fields}}}) {{}} }}"#
        );
        let error = compile(&source).unwrap_err();
        assert_eq!(error.code, "E_3D", "{source}");
        assert_eq!(error.at, source.find(invalid).unwrap(), "{source}");
    }
}

#[test]
fn failed_scene_discards_audio_but_keeps_sample_charges() {
    let source =
        "vela! 0.9;import * as d from \"std:3d\";import {pcm} from \"std:audio\";svg! {d.scene! {d.plane! $({x:0,y:0,z:0,width:1,height:1,texture:fragment {sound! $(pcm(.001,s=>.1));}});emit! $({kind:\"circle\",cx:0,cy:0,cz:0,r:-1});}}";
    let mut vm = Execution::new(Options::default());
    assert_eq!(
        vm.compile(crate::Output::SVG, source).unwrap_err().code,
        "E_3D"
    );
    assert!(vm.audio.events.is_empty());
    assert_eq!(vm.audio.sample_calls, 48);
}

#[test]
fn panel_artwork_is_published_with_the_scene() {
    let source = r#"vela! 0.9;import * as d from "std:3d";svg! {
        d.scene! camera=$({eye:[0,0,10],fx:40,fy:40,cx:30,cy:30}) {
            d.plane! $({x:0,y:0,z:0,width:1,height:1,texture:fragment {rect! 0 0 1 1 fill="url(#ink)";}});
        }
        defs! { linearGradient! id=ink; }
    }"#;
    let mut vm = Execution::new(Options {
        steps: true,
        ..Options::default()
    });
    vm.compile(crate::Output::SVG, source).unwrap();
    let first = vm
        .trace
        .events
        .iter()
        .find(|e| e["kind"] == "node")
        .unwrap();
    assert_eq!(first["name"], "std:3d.scene");
    assert_eq!(first["pending"], serde_json::json!(["ink"]));
}

#[test]
fn accumulated_camera_and_svg_namespace() {
    let source = r#"vela! 0.9;import * as d from "std:3d";s:svg! xmlns:s="http://www.w3.org/2000/svg" {
        d.scene! camera=$({eye:[0,0,10],fx:100,fy:120,cx:50,cy:50}) { d.line! $({x1:-1,y1:1,z1:0,x2:1,y2:1,z2:0}); }
        d.scene! camera=$({eye:[0,0,5],fx:100,fy:120,cx:50,cy:50}) { d.line! $({x1:-1,y1:1,z1:0,x2:1,y2:1,z2:0}); }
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
fn orbit_is_a_pose_and_camera_order_is_independent() {
    let src = r#"vela! 0.9;import * as d from "std:3d";svg! "0 0 100 100" {
        d.scene! camera=$({eye:[0,0,10],orbit:90,fx:80,fy:80,cx:50,cy:50}) {
            d.line! $({x1:-1,y1:0,z1:1,x2:-1,y2:1,z2:1}); }
    }"#;
    let svg = compile(src).unwrap();
    assert!(!svg.contains("<animate"));
    assert_eq!(
        svg,
        compile(&src.replace("eye:[0,0,10],orbit:90", "orbit:90,eye:[0,0,10]")).unwrap()
    );
    assert_ne!(svg, compile(&src.replace("orbit:90", "orbit:0")).unwrap());
    for invalid in [
        "orbit:null",
        "orbit:{angle:90,dur:1}",
        "orbit:t=>90*t",
        "light:{direction:t=>[0,1,t]}",
    ] {
        let e = compile(&src.replace("orbit:90", invalid)).unwrap_err();
        assert_eq!(e.code, "E_3D", "{invalid}");
    }
}

#[test]
fn composition_and_exact_determinant() {
    let source = r#"vela! 0.9;import * as d from "std:3d";svg! { d.scene! camera=$({eye:[0,0,10],fx:100,fy:100,cx:50,cy:50}) {
        d.group! options=$({transform:"translate(1 2 0)"}) {d.line! $({x1:0,y1:0,z1:0,x2:1,y2:0,z2:0,transform:"scale(2)"});}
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
