#![cfg(feature = "scene")]
use vela_core::{Execution, Options, Output};
const PROGRAM: &str = r#"vela! 0.9;
import {inspect} from "std:fragment";
import {assert} from "std:error";
const t=time+1;
const k=t*2;
function dot(x){fragment{circle! $x $viewport.height 3;}}
const f=dot(k+viewport.width);
const a=inspect(f,{time:2,viewport:[80,60]});
const b=inspect(f,{time:0,viewport:{width:20,height:30}});
assert(a.children[0].geometry.cx===86 && a.children[0].geometry.cy===60,"first");
assert(b.children[0].geometry.cx===22 && b.children[0].geometry.cy===30,"second");
svg! "0 0 100 50"{emit! $f; emit! $f;}"#;
#[test]
fn indirect_clock_and_viewport() {
    let mut vm = Execution::new(Options::default());
    let p = vm.prepare(PROGRAM).unwrap();
    let xml = String::from_utf8(
        vm.run_program(
            Output::scene(vela_core::scene::Time(1, 1)).preserve_svg(),
            &p,
        )
        .unwrap()
        .svg(vela_core::scene::Time(1, 1), &mut Default::default())
        .unwrap()
        .to_vec(),
    )
    .unwrap();
    assert_eq!(xml.matches("cx=\"104\" cy=\"50\"").count(), 2, "{xml}");
    for (before, after) in [
        ("time:2,", ""),
        (",viewport:[80,60]", ""),
        ("[80,60]", "[0,10]"),
    ] {
        let e = Execution::new(Options::default())
            .compile(Output::SVG, &PROGRAM.replace(before, after))
            .unwrap_err();
        assert_eq!(e.code, "E_INPUT", "{e:?}");
    }
}
#[test]
fn normalized_path_and_transform() {
    let src = r#"vela! 0.9;import {inspect} from "std:fragment";import {assert} from "std:error";
const f=fragment{g! transform="translate(10 20)" {path! "M2 3l4 5q1 2 3 4z" transform="scale(2)"; polygon! "1,2 3,4 5,6";}};
const children=inspect(f).children[0].children;
const p=children[0];
assert(p.geometry.segments[1][1]===6 && p.geometry.segments[2][0]==="Q","path");
assert(p.matrix[0]===2 && p.matrix[4]===10 && p.matrix[5]===20,"matrix");
assert(children[1].geometry.vertices[2][1]===6,"polygon");
svg! {emit! $f;}"#;
    let xml = Execution::new(Options::default())
        .compile(Output::SVG, src)
        .unwrap();
    assert!(String::from_utf8(xml)
        .unwrap()
        .contains("M2 3l4 5q1 2 3 4z"));
}

#[test]
fn inspection_debits_its_caller_and_does_not_publish_audio() {
    let source = r#"vela! 0.9;import {inspect} from "std:fragment";
const f=fragment {for(const i of [1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16]){circle! $i 1 1;}};
const s=inspect(f);svg!{}"#;
    for cancel in [false, true] {
        let mut vm = Execution::new(Options::default());
        if cancel {
            let mut n = 0;
            vm.budget.cancel = Some(Box::new(move || {
                n += 1;
                Ok(n >= 50)
            }));
        } else {
            vm.budget.limits.steps = 100;
        }
        let e = vm.compile(Output::SVG, source).unwrap_err();
        assert_eq!(e.code, "E_BUDGET", "{e:?}");
        assert_eq!(e.message.contains("canceled"), cancel);
        assert!(vm.document.nodes.is_empty());
    }
    let mut vm = Execution::new(Options::default());
    let err = vm
        .compile(
            Output::SVG,
            r#"vela! 0.9;import {inspect} from "std:fragment";
import {pcm} from "std:audio";
const f=fragment{circle! 1 2 3;sound! $(pcm(.1,x=>x));};const a=inspect(f);svg!{}"#,
        )
        .unwrap_err();
    assert_eq!(err.code, "E_READONLY");
    assert!(vm.audio.events.is_empty() && vm.document.nodes.is_empty());
    assert_eq!(vm.audio.sample_calls, 0);
}

#[test]
fn captured_inputs_are_resampled_or_rejected_after_writes() {
    for (init, f, modified) in [
        ("const [x]=[time+1];", "fragment{circle! $x 2 3;}", false),
        ("const {x}={x:time+1};", "fragment{circle! $x 2 3;}", false),
        (
            "const a={deep:[{xs:[time+1]}]};const b=a.deep[0].xs;b[0]=99;const x=a.deep[0].xs[0];",
            "fragment{circle! $x 2 3;}",
            true,
        ),
        ("let x=time+1;", "fragment{circle! $x 2 3;}", false),
        ("let x=1;x=time+1;", "fragment{circle! $x 2 3;}", true),
        (
            "const a=[time+1];const b=a;b[0]=99;const x=b[0];",
            "fragment{circle! $x 2 3;}",
            true,
        ),
        (
            "function dot(x){fragment{circle! $x 2 3;}}function wrap(y){dot(y+1)}",
            "wrap(time)",
            false,
        ),
        (
            "function mk(x){return ()=>fragment{circle! $x 2 3;};}const g=mk(time+1);",
            "g()",
            false,
        ),
    ] {
        let src = format!(
            r#"vela! 0.9; import {{inspect}} from "std:fragment";import {{assert}} from "std:error";{init}const f={f};const t=inspect(f,{{time:2}});assert(t.children[0].geometry.cx===3,"stale");svg! "0 0 100 100"{{emit! $f;}}"#
        );
        let mut vm = Execution::new(Options::default());
        let p = vm.prepare(&src).unwrap();
        let result = vm.run_program(
            Output::scene(vela_core::scene::Time(0, 1)).preserve_svg(),
            &p,
        );
        if modified {
            assert_eq!(result.err().unwrap().code, "E_READONLY", "{init}");
        } else {
            result.unwrap_or_else(|e| panic!("{init}: {e:?}"));
        }
    }
}

#[test]
fn xml_literals_do_not_dispatch_functions() {
    use vela_core::delivery::media::import_svg;
    for compact in [false, true] {
        let xml = br#"<svg xmlns="http://www.w3.org/2000/svg"><function/><my-widget/></svg>"#;
        let src = import_svg(xml, compact).unwrap();
        let bytes = Execution::new(Options::default())
            .compile(Output::SVG, &src)
            .unwrap();
        assert_eq!(bytes, xml);
    }
}

#[test]
fn json_and_children_keep_falsy_values_and_spreads_run_once() {
    let src = r#"vela! 0.9; import {assert} from "std:error";
let order="";
function mark(k,v){order=order+k;v}
function collect(x,children,y=mark("d",1),**attrs){
    assert(order==="abcd","order");
    assert(JSON.stringify(children)==='[null,false,0,""]',"children");
    assert(attrs.fill==="blue" && x===3 && y===1,"values");
    fragment{}
}
const data=JSON.parse('[null,false,0,""]');
svg!{collect! $(mark("a",3)) ...$(mark("b",{fill:"red"})) fill=blue {
    mark("c",99);emit! $(undefined);for(const i of data){emit! $i;}
}}"#;
    Execution::new(Options::default())
        .compile(Output::SVG, src)
        .unwrap();
}

#[test]
fn reserved_statements_do_not_suggest_a_declarative_suffix() {
    for stmt in ["var a=1;", "delete x;"] {
        let src = format!("vela! 0.9;{stmt}svg!;");
        let e = Execution::new(Options::default())
            .compile(Output::SVG, &src)
            .unwrap_err();
        assert_eq!(e.code, "E_UNSUPPORTED");
        assert_eq!(e.at, src.find(stmt).unwrap());
    }
}

#[test]
fn snapshot_reads_bound_camera_state_and_selected_clock() {
    let mut options = Options::default();
    options.inputs.camera = Some(serde_json::from_str(r#"{"eye":[0,0,20]}"#).unwrap());
    options.inputs.state = Some(serde_json::from_str(r#"{"y":3}"#).unwrap());
    let mut vm = Execution::new(options);
    let src = r#"vela! 0.9; import {inspect} from "std:fragment";
    const f=fragment{circle! $(camera?.eye?.[2]??7) $(state.y+time) 1;};
    const a=inspect(f,{time:.5}).children[0].geometry;
    svg! data-x=$a.cx data-y=$a.cy {emit! $f;}"#;
    let t = vela_core::scene::Time(1, 2);
    let scene = vm.compile(Output::scene(t).preserve_svg(), src).unwrap();
    let xml = scene.svg(t, &mut Default::default()).unwrap();
    let xml = std::str::from_utf8(&xml).unwrap();
    assert!(xml.contains(r#"data-x="20" data-y="3.5""#), "{xml}");
    assert!(xml.contains(r#"cx="20" cy="3.5""#), "{xml}");
}

#[test]
fn inspection_resolves_pure_builtins_and_rejects_disguised_effects() {
    let source = r#"vela! 0.9; import {inspect} from "std:fragment";
    import {println} from "std:io";
    import {assert} from "std:error";
    let n=0;
    function sin(t){n++;return t;}
    const f=fragment{circle! $(Math.max(Math.sin(time),2)) $(keyframes(time,[[0,1],[1,3]])) $(timeline(time,1).progress);};
    const g=inspect(f,{time:.5}).children[0].geometry;
    assert(g.cx===2 && g.cy===2 && g.r===.5,"wrong observation");svg!{}"#;
    Execution::new(Options::default())
        .compile(Output::SVG, source)
        .unwrap();
    for expr in [
        "sin(time)",
        "Math.random()",
        "(n=2)",
        "println(1)",
        "({sin:sin}).sin(time)",
    ] {
        let err = Execution::new(Options::default())
            .compile(Output::SVG, &source.replace("Math.sin(time)", expr))
            .unwrap_err();
        assert_eq!(err.code, "E_READONLY", "{expr}: {err:?}");
    }
}
