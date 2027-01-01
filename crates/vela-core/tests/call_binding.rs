#![cfg(feature = "spatial")]
use vela_core::{Execution, Options, Output};

fn check(src: &str) -> vela_core::Result<Vec<u8>> {
    Execution::new(Options::default()).compile(Output::SVG, src)
}

#[test]
fn named_native_and_user_calls_match_positional_layouts() {
    let src = r#"vela! 0.9;
import * as d from "std:3d";
import {assert} from "std:error";
import {sine,gain,pcm} from "std:audio";
function point(x,y,z=0){[x,y,z]}
const args=[1,2];
const p=point(...args,z:3);
assert(d.dot(b:p,a:[1,1,1])===6,"vector");
assert(d.box(depth:3,width:1,height:2).vertices.length===8,"mesh");
const view={eye:[0,0,10],cx:50,cy:50,fx:100,fy:100};
assert(d.project(point:[1,0,0],view:view)[0]===60,"camera");
const source=pcm(wave:gain(value:.25,wave:sine(freq:440)),duration:.001);
svg!{sound! $source track=2;
 d.scene! camera=$view {d.point! p=$({x:1,y:0,z:0,r:3}) style=$({fill:"red"});}
}"#;
    let xml = check(src).unwrap();
    assert!(String::from_utf8(xml).unwrap().contains("cx=\"60\""));
    let swapped = src.replace("point(...args,z:3)", "point(...args,y:3)");
    assert_eq!(check(&swapped).unwrap_err().code, "E_DUP_ATTR");
}

#[test]
fn bad_names_reject_before_argument_and_block_effects() {
    for (expr, code) in [
        (r#"d.project(point:error("bad"));"#, "E_FRAGMENT"),
        (r#"f(...[1],x:error("bad"));"#, "E_DUP_ATTR"),
    ] {
        let src = format!(
            r#"vela! 0.9;import {{error}} from "std:error";import * as d from "std:3d";function f(x){{x}} {expr} svg!{{}}"#
        );
        assert_eq!(check(&src).unwrap_err().code, code, "{expr}");
    }
    for expr in [
        "f(nope:error(\"bad\"));",
        "d.project(nope:error(\"bad\"));",
        "const a=[f];a[0](nope:error(\"bad\"));",
        "svg!{f! nope=$(error(\"bad\")) {emit! $(error(\"block\"));}}",
    ] {
        let source=format!("vela! 0.9;import {{error}} from \"std:error\";import * as d from \"std:3d\"; function f(x,children){{x}} {expr}");
        let e = check(&source).unwrap_err();
        assert_eq!(e.code, "E_FRAGMENT", "{expr}: {e:?}");
        assert!(e.message.contains("nope"));
    }
}

#[test]
fn inequality_preserves_strict_types_without_loose_equality() {
    check(
        r#"vela! 0.9;import {assert} from "std:error";
        assert(!false && 1!="1" && null!=undefined && !(1!=1) && 1!=="1","strict");
        svg!{}"#,
    )
    .unwrap();
    assert_eq!(
        check(r#"vela! 0.9;const x=1=="1";svg!{}"#)
            .unwrap_err()
            .code,
        "E_UNSUPPORTED"
    );
}

#[test]
fn winning_attribute_survives_record_wrappers() {
    for (make, field) in [
        ("spatial.point({x,y,z},attrs)", "r=-1"),
        ("({kind:\"rect\",x,y,z,height:1,...attrs})", "width=-1"),
    ] {
        let src = format!(
            r#"vela! 0.9;import * as spatial from "std:3d";
 function stage(children,**view){{spatial.scene(view,children)}}
 function shape(x,y,z,**attrs){{ {make} }}
 svg! "0 0 100 100"{{stage!{{shape! 0 0 0 ...$({{fill:"red"}}) {field};}}}}"#
        );
        let err = check(&src).unwrap_err();
        assert_eq!(err.code, "E_3D", "{err:?}");
        assert_eq!(err.at, src.find(field).unwrap(), "{err:?}");
    }
}

#[test]
fn deferred_drawings_use_the_submitting_iteration_and_literal_field_site() {
    let src = r#"vela! 0.9;
import * as d from "std:3d";
svg! "0 0 100 100" {
  d.scene! {
    for (let i=-2;i<=2;i+=4) {
      d.point! $({x:i,y:0,z:0}) $({r:1,fill:"blue"});
    }
  }
}"#;
    let mut vm = Execution::new(Options::default());
    vm.compile(Output::SVG, src).unwrap();
    let nodes = &vm.document.nodes[0].children;
    assert_eq!(nodes.len(), 2);
    assert_ne!(nodes[0].trace, nodes[1].trace);
    for node in nodes {
        assert_eq!(node.fields["r"].at, src.find("r:1").unwrap());
    }
}

#[test]
fn deferred_validation_replays_the_submitting_macro_site() {
    let src = r#"vela! 0.9;import * as d from "std:3d";
    function mesh3(vertices,faces){d.mesh({vertices,faces})}
    svg! "0 0 100 100" {d.scene! {macro bad(){mesh3! 0 0;} bad();}}"#;
    let err = check(src).unwrap_err();
    assert_eq!(err.at, src.find("mesh3!").unwrap());
    assert_eq!(err.details["node"]["name"], "mesh3");
    assert_eq!(err.stack[0].0, "bad");
}

#[test]
fn caller_effects_do_not_turn_a_pure_wrapper_into_an_effectful_function() {
    let src = r#"vela! 0.9;import * as d from "std:3d";
    function stage(children,**view){d.scene(view,children)}
    svg! "0 0 100 100" {stage! orbit=$(360*time) {d.point! $({x:Math.random(),y:1,z:2});}}"#;
    let build = |s: &str| Execution::new(Options::default()).compile(Output::PROGRAM, s);
    build(src).unwrap();
    let inside = src.replace("{d.scene", "{Math.random();d.scene");
    assert_eq!(build(&inside).unwrap_err().code, "E_STAGE_EFFECT");
}

#[test]
fn top_level_record_overflow_points_to_the_wrapper_call() {
    let src = r#"vela! 0.9; import * as d from "std:3d";
    function marker(x,y,z,**attrs){ d.point({x,y,z},attrs) }
    svg! "0 0 100 100" { d.scene! { marker! 2 0 0 transform="scale(1e24)"; } }"#;
    let err = check(src).unwrap_err();
    assert_eq!(err.code, "E_3D");
    assert_eq!(err.at, src.find("marker!").unwrap());
}
