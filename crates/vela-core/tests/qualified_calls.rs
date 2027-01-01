//! Built-in and user namespaces use the same lexical and offline bindings.
use vela_core::{
    frontend::format_source,
    scene::{Stats, Time},
    Execution, Options, Output, Program,
};

fn vm() -> Execution {
    Execution::new(Options::default())
}
fn source(lib: &str) -> Execution {
    Execution::new(Options {
        filename: "main.vela".into(),
        modules: [("lib.vela".into(), lib.into())].into(),
        ..Default::default()
    })
}
fn unit(name: &str, s: &str) -> String {
    let mut m = vm();
    m.options.filename = name.into();
    String::from_utf8(m.compile_unit(s).unwrap()).unwrap()
}
fn portable(main: &str, lib: &str) -> Program {
    let a = unit("main.vela", main);
    let b = unit("lib.vela", lib);
    let p = vm().link_units(&[a, b]).unwrap();
    let archive = vm().run_program(Output::PROGRAM, &p).unwrap();
    assert_eq!(archive, source(lib).compile(Output::PROGRAM, main).unwrap());
    vm().load_program(std::str::from_utf8(&archive).unwrap())
        .unwrap()
}
fn pose(program: &Program, t: i64) -> String {
    let scene = vm()
        .run_program(Output::scene(Time(0, 1)).preserve_svg(), program)
        .unwrap();
    String::from_utf8(scene.svg(Time(t, 1), &mut Stats::default()).unwrap()).unwrap()
}

const LIB: &str = r#"vela! 0.1;
export const x=2;
export function add(x,y=3){return x+y;}
export macro old(x){rect! $x 1 2 3;}
export function dot(x,c="red"){ fragment {circle! $(x+time) 5 1 fill=$c;} }
"#;

#[test]
fn namespace_calls_match_named_imports_and_preserve_macros() {
    let main = r#"vela! 0.9;import * as m from lib;import {old} from lib;
    svg! { m.dot! $(m.add(m.x)); emit! $(m.dot(8,"blue")); old(9); }"#;
    for text in [
        main.to_owned(),
        format_source(main, true).unwrap(),
        format_source(main, false).unwrap(),
    ] {
        let p = portable(&text, LIB);
        let xml = pose(&p, 1);
        assert!(
            xml.contains("cx=\"6\"") && xml.contains("cx=\"9\"") && xml.contains("<rect"),
            "{xml}"
        );
        assert_eq!(xml, pose(&source(LIB).prepare(&text).unwrap(), 1));
    }
    let main = r#"vela! 0.9;import * as m from lib;import * as io from "std:io";
        export function main(){io.println(m.add(m.x));return m.x;}"#;
    assert_eq!(
        vm().run_script(&portable(main, LIB), vec![]).unwrap(),
        (2, b"5\n".to_vec())
    );
}

#[test]
fn namespace_is_shallow_read_only_and_lexically_scoped() {
    for (body, code) in [
        ("svg!{m.absent!;}", "E_EXPORT"),
        ("svg!{m.old(1);}", "E_EXPORT"),
        ("svg!{const a=m;a.x=2;}", "E_READONLY"),
        ("const m=2;svg!;", "E_NAME"),
        ("import {x as m} from lib;svg!;", "E_NAME"),
    ] {
        let s = format!("vela! 0.9;import * as m from lib;{body}");
        assert_eq!(
            source(LIB).compile(Output::SVG, &s).unwrap_err().code,
            code,
            "{body}"
        );
    }
    let s = r#"vela! 0.9;import * as m from lib;import {obj} from lib;
        function pick(m){return m.x;}svg!{m.obj.x=4;circle! $(pick({x:3})) $obj.x 1;}"#;
    let p = portable(s, "vela! 0.9;export const obj={x:1};");
    assert!(pose(&p, 0).contains("cx=\"3\" cy=\"4\""));
}

#[test]
fn standard_namespace_keeps_native_identity() {
    let main = r#"vela! 0.9;import * as model from "std:3d";import * as m from lib;
        svg! "0 0 100 100"{model.scene! {model.mesh! $(model.box()) $({fill:"red"});}m.dot! 1;}"#;
    let p = portable(main, LIB);
    let xml = pose(&p, 0);
    assert!(xml.contains("<path") && xml.contains("<circle"), "{xml}");
}

const PANEL: &str = r#"vela! 0.9; import {pcm as toPCM} from "std:audio";
export function Panel(children=[], color="black") { fragment {
    g! fill=$color { for(const child of children) emit! $(child); }
} }
export function mark(x,c="red"){ fragment {circle! $(x+time) 1 1 fill=$c;} }
export function ignored(children){ fragment {rect! 1 2 3 4;} }
export function note(){ fragment {sound! $(toPCM('1ms',s=>.1));circle! 9 9 1;} }
"#;

#[test]
fn child_blocks_are_ordered_values_with_fresh_emission_scopes() {
    let main = r#"vela! 0.9;import * as ui from lib;
    let i=0;
    svg! {
        const f=ui.mark(20,"teal");
        ui.Panel! color=$((i++)?"red":"blue") {
            circle! $(i++) 1 1;
            ui.mark! $(i++);
            emit! $(f);
            ui.Panel! {
                for(let j=0;j<2;j++){ui.mark! $(4+j);}
                g! {rect! 1 2 3 4;}
            }
            emit! $(f);
        }
        circle! $i 1 1;
    }"#;
    let p = portable(main, PANEL);
    for t in [0, 1, 2, 1] {
        let xml = pose(&p, t);
        assert_eq!(xml, pose(&source(PANEL).prepare(main).unwrap(), t));
        let xs = xml
            .split("cx=\"")
            .skip(1)
            .map(|s| s.split('"').next().unwrap().parse::<i64>().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(xs, [1, 2 + t, 20 + t, 4 + t, 5 + t, 20 + t, 3], "{xml}");
        assert!(
            xml.contains("<g fill=\"blue\">")
                && xml.contains("<g fill=\"black\">")
                && xml.contains("<rect"),
            "{xml}"
        );
    }
}

#[test]
fn unused_child_bodies_are_not_emitted() {
    let s = r#"vela! 0.9;import {ignored,note} from lib;svg!{
        const unused=note();
        ignored! {note!;emit! $(unused);g! {circle! $missing 1 1;}}
    }"#;
    let program = portable(s, PANEL);
    let mut m = vm();
    let xml = String::from_utf8(m.run_program(Output::SVG, &program).unwrap()).unwrap();
    assert!(m.audio.events.is_empty());
    assert!(xml.contains("<rect") && !xml.contains("<circle"), "{xml}");
}

const PROJECT: &str = r#"vela! 0.9;
export function box(w,h,d=1){return {w,h,d};}
export function row(children){return children[0];}
export function scene(camera,children) { fragment {
    for(const b of children) {
        const scale=camera.f/(camera.z+b.d);
        rect! $(b.d) 0 $(scale*b.w) $(scale*b.h);
    }
} }"#;

#[test]
fn projection_is_an_ordinary_library_over_data_children() {
    let main = r#"vela! 0.9;import * as d3 from lib;
    const cam={f:100,z:100};
    svg! {d3.scene! camera=$cam {
        d3.box! 100 100 100;
        d3.row! { d3.box! 40 20 d=100; }
        emit! $(d3.box(20,30,100));
    }}"#;
    let p = portable(main, PROJECT);
    let xml = pose(&p, 0);
    assert_eq!(xml, pose(&source(PROJECT).prepare(main).unwrap(), 0));
    assert_eq!(xml.matches("<rect").count(), 3, "{xml}");
    for pair in [(50, 50), (20, 10), (10, 15)] {
        assert!(
            xml.contains(&format!("width=\"{}\" height=\"{}\"", pair.0, pair.1)),
            "{xml}"
        );
    }
}

#[test]
fn builtin_geometry_functions_are_values_in_user_blocks() {
    let s = r#"vela! 0.9;import * as d3 from "std:3d";import {Panel} from lib;
    svg! {Panel! {d3.box! 100 100 100; d3.box! 2;}}"#;
    let p=portable(s,"vela! 0.9;export function Panel(children){ fragment {circle! $children.length $children[0].vertices.length 1;} }");
    let xml = pose(&p, 0);
    assert!(xml.contains("cx=\"2\" cy=\"8\""), "{xml}");
}

#[test]
fn invalid_child_slots_and_collection_limits_are_diagnosed() {
    for (body, code) in [
        ("ui.Panel! children=$([]) {}", "E_DUP_ATTR"),
        ("ui.mark! 1 {}", "E_FRAGMENT"),
        ("ui.Panel! other=1 {}", "E_FRAGMENT"),
        ("ui.Panel! { emit! $(12); }", "E_FRAGMENT"),
    ] {
        let s = format!("vela! 0.9;import * as ui from lib;svg!{{{body}}}");
        assert_eq!(
            source(PANEL).compile(Output::SVG, &s).unwrap_err().code,
            code
        );
    }
    let mut m = source(PANEL);
    m.budget.limits.array = 5;
    let s = "vela! 0.9;import {Panel} from lib;svg!{Panel!{for(let i=0;i<6;i++){circle! $i 1 1;}}}";
    assert_eq!(m.compile(Output::SVG, s).unwrap_err().code, "E_BUDGET");
}

#[test]
fn child_origin_reaches_the_argument_in_the_importing_file() {
    let s = r#"vela! 0.9;import * as m from lib;
    svg! { m.Panel! {m.mark! 1 c="teal";} }"#;
    let p = portable(s, PANEL);
    let mut player = vm();
    player
        .run_program(Output::scene(Time(1, 1)).preserve_svg(), &p)
        .unwrap();
    let doc = player.manifest(&[]);
    let info = &doc["inspection"];
    let instance = &info["instances"][2];
    let field = &info["headers"][instance["header"].as_u64().unwrap() as usize]["fill"];
    assert_eq!(field["argument"]["file"], "main.vela");
    assert_eq!(
        field["argument"]["offset"],
        s.split("\"teal\"").next().unwrap().chars().count()
    );
    assert_eq!(doc["origins"][2]["file"], "lib.vela");
}

#[test]
fn child_control_and_clock_effects_are_checked_when_consumed() {
    let bad = "vela! 0.9;import * as ui from lib;svg!{ui.Panel! { if(time>1) ui.note!; }}";
    assert_eq!(source(PANEL).prepare(bad).err().unwrap().code, "E_STAGE");
    assert_eq!(
        vm().link_units(&[unit("main.vela", bad), unit("lib.vela", PANEL)])
            .err()
            .unwrap()
            .code,
        "E_STAGE"
    );
    let good = "vela! 0.9;import * as ui from lib;svg!{ui.Panel! {ui.note!;}}";
    let p = portable(good, PANEL);
    let mut m = vm();
    let scene = m
        .run_program(Output::scene(Time(0, 1)).preserve_svg(), &p)
        .unwrap();
    for t in [1, 2, 1] {
        scene.svg(Time(t, 1), &mut Stats::default()).unwrap();
    }
    assert_eq!(m.audio.events.len(), 1);
}

#[test]
fn ordinary_import_binds_children_and_default_data_parameters() {
    let s="vela! 0.9;import {scene as Project,box} from lib;svg!{Project! camera=$({z:99,f:100}){box! 40 20;}}";
    let p = portable(s, PROJECT);
    assert!(pose(&p, 0).contains("width=\"40\" height=\"20\""));
}

#[test]
fn variadic_elements_receive_only_actual_arguments() {
    let lib = "vela! 0.9;export function numbers(...xs){ fragment {circle! $xs.length 1 1;} }";
    let main="vela! 0.9;import * as m from lib;svg!{m.numbers!;emit! $(m.numbers());m.numbers! 1 2 3;emit! $(m.numbers(1,2,3));}";
    let p = portable(main, lib);
    let xml = pose(&p, 0);
    assert_eq!(xml.matches("cx=\"0\"").count(), 2, "{xml}");
    assert_eq!(xml.matches("cx=\"3\"").count(), 2, "{xml}");
}

#[test]
fn standard_effects_cannot_hide_in_namespace_aliases() {
    for read in ["a.read", "[a.read].concat([])[0]"] {
        let s = format!(
            r#"vela! 0.9;import * as a from "std:audio"; const io={read};svg!{{if(time>2){{const v=io("./m.wav");}}}}"#
        );
        assert_eq!(vm().prepare(&s).err().unwrap().code, "E_STAGE_EFFECT");
    }
}

#[test]
fn calls_without_a_result_omit_children_in_both_spellings() {
    let lib = "vela! 0.9;export function empty(){} export function data(){return null;}
       export function Panel(children){ fragment {circle! $children.length $(children[0]===null?1:0) 1;} }";
    let main = "vela! 0.9;import * as m from lib;svg!{
       m.Panel! { m.empty!; emit! $(m.empty()); m.data!; emit! $(m.data()); }
    }";
    assert!(pose(&portable(main, lib), 0).contains("cx=\"2\" cy=\"1\""));
}

#[test]
fn qualified_calls_check_static_signatures_and_respect_shadowing() {
    let lib = "vela! 0.9;export function typed(x:ℝ){return x;} export const k=2;";
    for expr in ["m.typed()", "m.k()"] {
        let s = format!("vela! 0.9;import * as m from lib;svg!{{circle! $({expr}) 2 3;}}");
        let result = vm().link_units(&[unit("main.vela", &s), unit("lib.vela", lib)]);
        assert_eq!(result.err().unwrap().code, "E_SIGNATURE", "{expr}");
    }
    let main = "vela! 0.9;import * as m from lib;
        function pick(m){return m.k();}svg!{circle! $(pick({k:()=>4})) 2 3;}";
    assert!(pose(&portable(main, lib), 0).contains("cx=\"4\""));
    for tag in ["m.typed", "m.k"] {
        let s = format!("vela! 0.9;import * as m from lib;svg!{{{tag}!;}}");
        assert_eq!(
            source(lib).compile(Output::SVG, &s).unwrap_err().code,
            "E_FRAGMENT"
        );
    }
}

#[test]
fn xml_filter_and_computation_use_the_same_bindings_before_and_after_link() {
    let lib = "vela! 0.7;\nexport function filter(x){return x;}";
    for main in [
        "vela! 0.9;\nimport {filter} from lib;svg!{defs!{filter! id=f;}circle! $(filter(3)) 1 2;}",
        "vela! 0.9;import {filter as calc} from lib;svg!{defs!{filter! id=f;}circle! $(calc(3)) 1 2;}",
        "vela! 0.9;import * as m from lib;svg!{defs!{filter! id=f;}circle! $(m.filter(3)) 1 2;}",
        "vela! 0.9;import {filter} from lib;function other(filter){return filter;}svg!{defs!{filter! id=f;}circle! $(filter(3)) 1 2;}",
        "vela! 0.9;import {filter} from lib;function Panel(children){ fragment {defs!{for(const x of children)emit! $(x);}} }svg!{Panel!{filter! id=f;}circle! $(filter(3)) 1 2;}",
        "vela! 0.9;import {filter} from lib;svg!{defs!{filter! id=f;}{const filter=x=>x+1;circle! $(filter(2)) 1 2;}}",
    ] {
        let archive = portable(main, lib);
        let actual = vm().run_program(Output::SVG, &archive).unwrap();
        assert_eq!(actual, source(lib).compile(Output::SVG, main).unwrap());
        let xml = String::from_utf8(actual).unwrap();
        assert!(xml.contains("<filter id=\"f\"") && xml.contains("cx=\"3\""), "{xml}");
    }
}

#[test]
fn a_shadow_does_not_disable_checks_at_another_site() {
    let main = "vela! 0.9;import {dot as mark} from lib;function helper(mark){return mark;} svg!{mark! c=red;}";
    let entry = unit("main.vela", main);
    let ok = unit(
        "lib.vela",
        "vela! 0.9;export function dot(c){ fragment {circle! 1 1 1 fill=$c;} }",
    );
    vm().link_units(&[&entry, &ok]).unwrap();
    for src in [
        "export function dot(c){return c;}",
        "export function dot(c,r:ℕ){ fragment {circle! 1 1 $r fill=$c;} }",
    ] {
        let lib = unit("lib.vela", &format!("vela! 0.9;{src}"));
        assert_eq!(
            vm().link_units(&[&entry, &lib]).err().unwrap().code,
            "E_SIGNATURE"
        );
    }
    let lib = unit(
        "lib.vela",
        "vela! 0.9;export function filter(x:ℝ){return x;}",
    );
    for main in [
        "import {filter} from lib;svg!{defs!{filter! id=f;}circle! $(filter()) 1 2;}",
        "import {filter} from lib;svg!{defs!{filter! 2;}}",
        "import * as m from lib;function f(m){return m.filter();}svg!{circle! $(m.filter()) 1 2;}",
        "import {filter} from lib;svg!{{const filter=()=>1;circle! $(filter()) 1 1;}circle! $(filter()) 1 1;}",
    ] {
        let unit = unit("main.vela",&format!("vela! 0.9;{main}"));
        assert_eq!(vm().link_units(&[&unit,&lib]).err().unwrap().code,"E_SIGNATURE","{main}");
    }
    let main = unit(
        "main.vela",
        "vela! 0.9;import {filter} from lib;svg!{defs!{filter! id=f;}}",
    );
    let lib = unit(
        "lib.vela",
        "vela! 0.9;export function filter(id,r:ℕ){ fragment {circle! $r 1 1;} }",
    );
    assert_eq!(
        vm().link_units(&[main, lib]).err().unwrap().code,
        "E_SIGNATURE"
    );
}

#[test]
fn script_signatures_are_checked_even_in_dead_branches() {
    let lib = "vela! 0.9;export function f(n:ℕ){return n;}";
    let bad = "vela! 0.9;import {f} from lib;export function main(){return true ? 0 : f();}";
    let mut compiler = source(lib);
    let a = compiler.compile(Output::PROGRAM, bad).err().unwrap();
    let b = vm()
        .link_units(&[unit("main.vela", bad), unit("lib.vela", lib)])
        .err()
        .unwrap();
    assert_eq!(a.code, "E_SIGNATURE");
    assert_eq!(
        (&a.code, a.file, a.at, &a.message),
        (&b.code, b.file, b.at, &b.message)
    );
    let good = bad.replace("f();", "f(1/0);");
    let program = portable(&good, lib);
    let mut first = source(lib);
    let original = first.prepare(&good).unwrap();
    let mut one = vm();
    let mut two = vm();
    assert_eq!(one.run_script(&original, vec![]).unwrap(), (0, vec![]));
    assert_eq!(two.run_script(&program, vec![]).unwrap(), (0, vec![]));
    assert_eq!(
        (one.budget.steps, one.budget.allocated),
        (two.budget.steps, two.budget.allocated)
    );
}
