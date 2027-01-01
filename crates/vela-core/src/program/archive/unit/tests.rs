use super::*;

fn vm() -> Execution {
    Execution::new(Options::default())
}

fn object(name: &str, body: &str) -> String {
    let mut compiler = vm();
    compiler.options.filename = name.into();
    let data = compiler.compile_unit(&format!("vela! 0.9;{body}")).unwrap();
    assert!(compiler.binding.stats.0["frontend_parsed_bytes"] > 0);
    String::from_utf8(data).unwrap()
}

fn error(data: &[&str]) -> Error {
    vm().link_units(data).err().expect("link should fail")
}

fn edit(unit: &str, change: impl FnOnce(&mut Json)) -> String {
    let (mut obj, _) = decode::<Json>(unit, MAGIC, 1 << 20).unwrap();
    change(&mut obj);
    String::from_utf8(vm().encode(MAGIC, &obj).unwrap()).unwrap()
}

#[test]
fn preserve_nested_entry_without_imports() {
    let entry = object("src/main.vela", "svg!;");
    let mut linker = vm();
    let linked = linker.link_units(&[entry]).unwrap();
    let app = linker.run_program(Output::PROGRAM, &linked).unwrap();
    let sources = Execution::program_sources(std::str::from_utf8(&app).unwrap()).unwrap();
    assert_eq!(sources[0].name, "src/main.vela");
}

#[test]
#[cfg(feature = "scene")]
fn only_instructions_drive_link_and_playback() {
    let entry = object(
        "main.vela",
        "import {x} from lib; seed! 3; svg! {if(time>=0) circle! $(x(time)+Math.random()) 3 2;}",
    );
    let lib = object("lib.vela", "export function x(t){return t+2;}");
    let render = |data: &[String]| {
        let mut linker = vm();
        let linked = linker.link_units(data).unwrap();
        assert_eq!(linker.binding.stats.0["program_links"], 1);
        assert!(!linker.binding.stats.0.contains_key("frontend_parsed_bytes"));
        assert!(!linked.0.sites.is_empty());
        let bytes = linker.run_program(Output::PROGRAM, &linked).unwrap();
        let mut player = vm();
        let app = player
            .load_program(std::str::from_utf8(&bytes).unwrap())
            .unwrap();
        let scene = player
            .run_program(Output::scene(scene::Time(1, 1)).preserve_svg(), &app)
            .unwrap();
        assert!(!player.binding.stats.0.contains_key("frontend_parsed_bytes"));
        scene
            .svg(scene::Time(1, 1), &mut Default::default())
            .unwrap()
    };
    let data = [entry, lib];
    let svg = render(&data);
    assert!(String::from_utf8_lossy(&svg).contains("<circle"));
    // Keep the coordinate system, erase every source token including the
    // version, import, random property, numeric literals and all syntax.
    let censored = data.map(|s| {
        edit(&s, |obj| {
            obj["source"] = "?".repeat(obj["source"].as_str().unwrap().len()).into();
        })
    });
    assert_eq!(render(&censored), svg);
}

#[test]
fn script_reuses_linked_code_but_never_module_state_or_a_canvas() {
    let entry = object(
        "app.vela",
        r#"import {println} from "std:io";
        import {list} from lib; import {a} from helper;
        export function main(args){println(a===list);return list.push(args[0]);}"#,
    );
    let lib = object("lib.vela", "export const list=[];");
    let helper = object(
        "helper.vela",
        "import {list} from lib;const init=list.push(1);export const a=list;",
    );
    let units = [entry, lib, helper].map(|s| {
        edit(&s, |obj| {
            obj["source"] = "?".repeat(obj["source"].as_str().unwrap().len()).into();
        })
    });
    let program = vm().link_units(&units).unwrap();
    let bytes = vm().run_program(Output::PROGRAM, &program).unwrap();
    let mut loader = vm();
    let archive = loader
        .load_program(std::str::from_utf8(&bytes).unwrap())
        .unwrap();
    assert!(!loader.binding.stats.0.contains_key("frontend_parsed_bytes"));
    let mut costs = vec![];
    for p in [&program, &archive, &archive] {
        let mut player = vm();
        let result = player.run_script(p, vec!["a".into()]).unwrap();
        assert_eq!(result, (2, b"true\n".to_vec()));
        assert!(player.document.nodes.is_empty() && player.audio.pcm.is_empty());
        assert_eq!(player.budget.node_count, 0);
        costs.push((
            player.budget.steps,
            player.budget.allocated,
            player.budget.output_bytes,
        ));
        assert_eq!(player.run_script(p, vec![]).unwrap_err().code, "E_TYPE");
    }
    assert!(costs.windows(2).all(|w| w[0] == w[1]));
}

#[test]
fn malformed_objects_are_rejected_before_binding() {
    let entry = object("main.vela", "import {f} from lib; svg! x=$(f(3));");
    let lib = object("lib.vela", "export function f(x){return 2*x;}");
    let bad = [
        lib.replace("/unit-2 ", "/unit-9 "),
        format!("{lib}x"),
        edit(&lib, |j| {
            j["program"]["block"]["declarations"][0] = 9.into()
        }),
        edit(&lib, |j| {
            j["program"]["imports"] = json!([{"path":"./f.vela","names":[["f","f",0]],"at":0}])
        }),
        edit(&lib, |j| {
            j["exports"]["f"]["Function"]["parameters"] = json!([])
        }),
        edit(&lib, |j| j["program"]["exports"] = json!(["private"])),
        edit(&lib, |j| j["program"]["version"] = "invalid".into()),
        edit(&lib, |j| {
            j["program"]["block"]["code"][0]["byte"] = 99.into()
        }),
    ];
    for data in bad {
        assert_eq!(error(&[&entry, &data]).code, "E_PROGRAM");
    }
    for path in ["/lib.vela", "../lib.vela", "C:/lib.vela", "p//lib.vela"] {
        let bad = edit(&lib, |j| j["name"] = path.into());
        assert_eq!(error(&[&entry, &bad]).code, "E_IMPORT_PATH");
    }
    let app = vm().compile(Output::PROGRAM, "vela! 0.9; svg!;").unwrap();
    assert_eq!(
        error(&[std::str::from_utf8(&app).unwrap()]).code,
        "E_PROGRAM"
    );
}

#[test]
fn check_call_signatures_without_restricting_javascript_values() {
    let entry = object(
        "main.vela",
        "import {f as draw} from lib; svg! x=$(draw(1));",
    );
    for body in [
        "export const f=5;",
        "export macro f(x){}",
        "export function f(x,y:ℝ){return x+y;}",
        "export function f(x,[y]){return y;}",
    ] {
        let lib = object("lib.vela", body);
        let err = error(&[&entry, &lib]);
        assert_eq!(
            (err.code.as_str(), err.file),
            ("E_SIGNATURE", Some(0)),
            "{body}"
        );
    }
    for body in [
        "export const f=x=>x;",
        "export function f(){return 9;}",
        "export function f(x,y){return y??x;}",
        "export function f(x,y=3,...z){return x+y;}",
    ] {
        vm().link_units(&[&entry, &object("lib.vela", body)])
            .unwrap();
    }
    let local = object(
        "main.vela",
        "import {f} from lib; svg! { const f=x=>x; circle! $(f(1)) 0 2; }",
    );
    vm().link_units(&[&local, &object("lib.vela", "export const f=5;")])
        .unwrap();
}

#[test]
fn reanalyze_effects_and_preserve_component_contracts() {
    let entry = object("main.vela", "import {paint} from lib; svg! {paint(time);}");
    let good = object("lib.vela", "export macro paint(t){circle! $t 5 2;}");
    let bad = object("lib.vela", "export macro paint(t){seed! $t;}");
    vm().link_units(&[&entry, &good]).unwrap();
    let err = error(&[&entry, &bad]);
    assert_eq!((err.code.as_str(), err.file), ("E_STAGE", Some(1)));
    assert_eq!(err.call_files, [0]);

    let entry = object(
        "main.vela",
        "import {r} from lib; params!(x:ℕ[1,4]=2); svg! {circle! 1 2 $(r(x));}",
    );
    let lib = object(
        "lib.vela",
        "export function r(x:ℕ[1,3]){return x;} verify! ideal {r(2)=2;}",
    );
    let p = vm().link_units(&[entry, lib]).unwrap();
    let mut player = vm();
    player.options.params.insert("x".into(), 3.);
    let pose = player.run_program(Output::SVG, &p).unwrap();
    assert!(String::from_utf8_lossy(&pose).contains("r=\"3\""));
    let mut player = vm();
    player.options.params.insert("x".into(), 4.);
    let err = player.run_program(Output::SVG, &p).unwrap_err();
    assert_eq!(err.file, Some(1));
}

#[test]
fn replace_element_library_without_recompiling_entry_or_reading_source_tokens() {
    let body = r#"import {dot as mark, stamp} from lib;
        svg! { mark! color=red at=500ms; const held=mark(1,"blue"); emit! $(held); emit! $(stamp); }"#;
    let entry = object("main.vela", body);
    let library = |factor| {
        let track = if cfg!(feature = "media") {
            "sound! $(toPCM('1ms',s=>.25)) begin=$at;"
        } else {
            ""
        };
        object(
            "lib.vela",
            &format!(
                r#"
        import {{pcm as toPCM}} from "std:audio"; export function dot(at, color) {{ fragment {{
            circle! $(at*{factor}) 4 2 fill=$color;
            {track}
        }} }}
        export const stamp=fragment {{ rect! 0 0 1 1; }};"#
            ),
        )
    };
    let erased = |s: &str| {
        edit(s, |j| {
            j["source"] = "?".repeat(j["source"].as_str().unwrap().len()).into();
        })
    };
    let render = |a: &str, b: &str| {
        let mut linker = vm();
        let linked = linker.link_units(&[a, b]).unwrap();
        let data = linker.run_program(Output::PROGRAM, &linked).unwrap();
        let mut player = vm();
        let program = player
            .load_program(std::str::from_utf8(&data).unwrap())
            .unwrap();
        let svg = player.run_program(Output::SVG, &program).unwrap();
        assert!(!linker.binding.stats.0.contains_key("frontend_parsed_bytes"));
        assert!(!player.binding.stats.0.contains_key("frontend_parsed_bytes"));
        let manifest = player.manifest(&[]);
        let source = format!("vela! 0.9;{body}");
        let origin = &manifest["origins"][2];
        assert_eq!(origin["file"], "lib.vela");
        assert_eq!(origin["calls"][0]["file"], "main.vela");
        assert_eq!(
            origin["calls"][0]["offset"],
            source.find("mark(").unwrap() + 4
        );
        let info = &manifest["inspection"];
        let id = info["elements"][2].as_u64().unwrap() as usize;
        let header = info["instances"][id]["header"].as_u64().unwrap() as usize;
        assert_eq!(
            info["headers"][header]["fill"]["argument"]["offset"],
            source.find("\"blue\"").unwrap()
        );
        #[cfg(feature = "media")]
        assert_eq!(
            player
                .audio
                .events
                .iter()
                .map(|e| e.start)
                .collect::<Vec<_>>(),
            [24000, 48000]
        );
        String::from_utf8(svg).unwrap()
    };
    let (a, b) = (library(10), library(20));
    let svg = render(&entry, &a);
    assert!(
        svg.contains("cx=\"5\"") && svg.contains("fill=\"blue\"") && svg.contains("<rect"),
        "{svg}"
    );
    assert_eq!(render(&erased(&entry), &erased(&a)), svg);
    let changed = render(&entry, &b);
    assert!(
        changed.contains("cx=\"20\"") && !changed.contains("cx=\"5\""),
        "{changed}"
    );
}

#[test]
fn validate_element_and_fragment_interfaces_through_aliases() {
    let entry = object(
        "main.vela",
        "import {dot as mark} from lib; svg! {mark! c=red;}",
    );
    let good = object(
        "lib.vela",
        "export function dot(c){ fragment {circle! 1 2 3 fill=$c;} }",
    );
    let broken = edit(&good, |j| {
        j["exports"]["dot"]["Element"]["names"] = json!(["x"])
    });
    assert_eq!(error(&[&entry, &broken]).code, "E_PROGRAM");
    for src in [
        "export function dot(c) {return fragment{circle! 1 2 3 fill=$c;};}",
        "export const dot=c=>fragment{circle! 1 2 3 fill=$c;};",
    ] {
        vm().link_units(&[&entry, &object("lib.vela", src)])
            .unwrap();
    }
    for src in [
        "export const dot=fragment{circle! 1 2 3;};",
        "export function dot(c){return c;}",
        "export function dot(c,r:ℕ){ fragment {circle! 1 2 $r fill=$c;} }",
    ] {
        let e = error(&[&entry, &object("lib.vela", src)]);
        assert_eq!((e.code.as_str(), e.file), ("E_SIGNATURE", Some(0)), "{src}");
    }
    let call = object(
        "main.vela",
        "import {dot} from lib; svg! {emit! $(dot(1));}",
    );
    let value = object("lib.vela", "export const dot=fragment{circle! 1 2 3;};");
    assert_eq!(error(&[&call, &value]).code, "E_SIGNATURE");
    let emit = object("main.vela", "import {dot} from lib; svg! {emit! $(dot);}");
    assert_eq!(error(&[&emit, &good]).code, "E_SIGNATURE");
    let moving = object("main.vela", "import {dot} from lib; svg! {dot! $time;}");
    let audio = object(
        "lib.vela",
        "import {pcm as toPCM} from \"std:audio\";export function dot(t){ fragment {sound! $(toPCM('1ms',s=>s)) begin=$t;} }",
    );
    let e = error(&[&moving, &audio]);
    assert_eq!((e.code.as_str(), e.file), ("E_STAGE", Some(1)));
    assert_eq!(e.call_files, [0]);
}
