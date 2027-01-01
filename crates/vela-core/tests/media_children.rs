use vela_core::{Execution, Options, Output};

fn vm(name: &str, src: &str) -> Execution {
    Execution::new(Options {
        filename: name.into(),
        modules: [("lib.vela".into(), src.into())].into(),
        ..Default::default()
    })
}

fn unit(name: &str, text: &str) -> String {
    String::from_utf8(vm(name, "").compile_unit(text).unwrap()).unwrap()
}

#[test]
fn tags_bind_library_and_user_children_to_the_same_ordered_arguments() {
    const LIB: &str = r#"vela! 0.9;
    import * as d3 from "std:3d";
    import {float32} from "std:audio";
    export function empty(){}
    export function box(w,h,d){return d3.box(w,h,d);}
    export function scene(camera,children){ fragment {emit! $(d3.scene(camera,children));} }
    export function pcm(){return {sampleRate:48000,channels:1,frames:4,read:(start,count)=>float32([.25,.5,-.25,-.5].slice(start,start+count))};}
    "#;
    let mut expected = None;
    for body in [
        "emit! $(d3.scene(cam,[d3.box(100,100,100)]));",
        "d3.scene! camera=$cam { d3.box! 100 100 100; }",
        "ui.scene! camera=$cam { ui.box! 100 100 100; }",
        "ui.scene! camera=$cam { d3.box! depth=100 width=100 height=100; }",
        "d3.scene! camera=$cam { ui.box! 100 100 100; }",
        "d3.scene! camera=$cam { ui.empty!; ui.box! 100 100 100; emit! $(ui.empty()); }",
    ] {
        let main = format!(
            r#"vela! 0.9;
        import * as d3 from "std:3d"; import * as ui from lib;
        const cam={{eye:[0,0,300],fx:160,fy:160}}, source=ui.pcm();
        svg! "0 0 120 120" {{ {body} sound! $source begin=1ms; }}"#
        );
        let mut compiler = vm("main.vela", LIB);
        let src = compiler.prepare(&main).unwrap();
        let linked = vm("main.vela", "")
            .link_units(&[unit("main.vela", &main), unit("lib.vela", LIB)])
            .unwrap();
        let archive = vm("main.vela", "")
            .run_program(Output::PROGRAM, &linked)
            .unwrap();
        let offline = vm("main.vela", "")
            .load_program(std::str::from_utf8(&archive).unwrap())
            .unwrap();
        for p in [&src, &offline] {
            let mut host = vm("main.vela", "");
            let xml = host.run_program(Output::SVG, p).unwrap();
            assert!(std::str::from_utf8(&xml).unwrap().contains("<path"));
            let mut audio = vm("main.vela", "");
            audio.run_program(Output::AUDIO, p).unwrap();
            let pcm = audio.audio.pcm.clone();
            assert_eq!(pcm.len(), 52 * 8);
            assert_eq!(
                f32::from_le_bytes(pcm[48 * 8..48 * 8 + 4].try_into().unwrap()),
                0.25
            );
            let rendered = (xml, pcm);
            assert_eq!(
                expected.get_or_insert_with(|| rendered.clone()),
                &rendered,
                "{body}"
            );
        }
    }
}

#[test]
fn unknown_members_and_invalid_slots_fail_during_staging_and_linking() {
    for (body, code) in [
        ("d3.absent! 1;", "E_EXPORT"),
        ("d3.scene! bogus=1 {}", "E_FRAGMENT"),
        ("d3.scene! camera=1 camera=2 {}", "E_DUP_ATTR"),
        ("d3.scene! {d3.box! 1 2 3 4;}", "E_FRAGMENT"),
        ("d3.scene! {d3.box! wrong=1;}", "E_FRAGMENT"),
        ("d3.box! 1 2 3;", "E_FRAGMENT"),
    ] {
        let main = format!(r#"vela! 0.9;import * as d3 from "std:3d"; svg! {{ {body} }}"#);
        let direct = vm("main.vela", "")
            .prepare(&main)
            .err()
            .unwrap_or_else(|| panic!("expected staging error in {body}"));
        let linked = vm("main.vela", "")
            .link_units(&[unit("main.vela", &main)])
            .err()
            .unwrap();
        assert_eq!(direct.code, code, "{body}");
        assert_eq!((direct.at, direct.code), (linked.at, linked.code), "{body}");
    }
}
