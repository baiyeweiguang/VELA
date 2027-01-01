//! A script must not activate a media provider, even in a full build.
use vela_core::{Execution, Options, Output};

fn cold(vm: &Execution) {
    assert!(!vm.audio.initialized());
    assert!(!vm.extension.initialized());
}

#[test]
fn media_stays_cold_across_compile_link_load_and_execution() {
    let source = r#"vela! 0.9;import {println} from "std:io";
export function main(args){println(args[0]);return args.length;}"#;
    let mut compiler = Execution::script(Options {
        filename: "main.vela".into(),
        ..Default::default()
    });
    cold(&compiler);
    let unit = String::from_utf8(compiler.compile_unit(source).unwrap()).unwrap();
    cold(&compiler);

    let mut linker = Execution::script(Options::default());
    let program = linker.link_units(&[unit]).unwrap();
    let package =
        String::from_utf8(linker.run_program(Output::PROGRAM, &program).unwrap()).unwrap();
    assert!(linker.manifest(package.as_bytes())["audio"].is_null());
    cold(&linker);
    for mut vm in [
        Execution::script(Options::default()),
        Execution::new(Options::default()),
    ] {
        let program = vm.load_program(&package).unwrap();
        cold(&vm);
        let result = vm.run_script(&program, vec!["hello".into()]).unwrap();
        assert_eq!(result, (1, b"hello\n".to_vec()));
        cold(&vm);
    }
}

#[test]
fn absent_provider_is_reported_at_the_call() {
    for (module, name) in [("std:audio", "noise"), ("std:3d", "icosahedron")] {
        let src = format!(
            r#"vela! 0.9;import {{{name}}} from "{module}";
export function main(args){{{name}(2);return 0;}}"#
        );
        let mut vm = Execution::script(Options::default());
        if module == "std:3d" && !cfg!(feature = "spatial") {
            let err = vm.prepare(&src).err().unwrap();
            assert_eq!(err.code, "E_IMPORT_NOT_FOUND");
            assert_eq!(err.at, src.find('"').unwrap());
            cold(&vm);
            continue;
        }
        let program = vm.prepare(&src).unwrap();
        cold(&vm);
        let err = vm.run_script(&program, vec![]).unwrap_err();
        assert_eq!(err.code, "E_UNSUPPORTED");
        assert_eq!(err.at, src.find("(2)").unwrap());
        cold(&vm);
    }
}

#[test]
fn resource_policy_and_argument_errors_match_without_a_provider() {
    for arg in ["0", r#""./missing.wav""#] {
        let src = format!(
            r#"vela! 0.9;import {{read}} from "std:audio";
export function main(args){{read({arg});}}"#
        );
        let diagnostic = |mut vm: Execution| {
            let program = vm.prepare(&src).unwrap();
            let err = vm.run_script(&program, vec![]).unwrap_err();
            cold(&vm);
            (err.code, err.at, err.message)
        };
        assert_eq!(
            diagnostic(Execution::script(Options::default())),
            diagnostic(Execution::new(Options::default()))
        );
    }
}

#[test]
fn declaration_only_programs_link_but_only_script_entries_run() {
    for body in [
        "export const main=()=>0;",
        "export function main(){if(true)return 0;return fragment{circle! 1 2 3;};}",
        "export function other(){7}",
    ] {
        let src = format!("vela! 0.9;{body}");
        let host = || {
            Execution::new(Options {
                filename: "lib.vela".into(),
                ..Default::default()
            })
        };
        let whole = host().compile(Output::PROGRAM, &src).unwrap();
        let unit = String::from_utf8(host().compile_unit(&src).unwrap()).unwrap();
        let mut linker = host();
        let linked = linker.link_units(&[&unit]).unwrap();
        assert!(linked.is_library());
        assert_eq!(linker.run_program(Output::PROGRAM, &linked).unwrap(), whole);
        let loaded = host()
            .load_program(std::str::from_utf8(&whole).unwrap())
            .unwrap();
        for program in [host().prepare(&src).unwrap(), linked, loaded] {
            let error = host().run_script(&program, vec![]).unwrap_err();
            assert_eq!(error.code, "E_MODULE");
            assert_eq!(
                error.at,
                if body.contains("main") {
                    src.find("export ").unwrap() + "export ".len()
                } else {
                    0
                }
            );
        }
        let name = if body.contains("main") {
            "main"
        } else {
            "other"
        };
        let entry =
            format!("vela! 0.9;import {{{name} as f}} from lib;export function main(){{f()}}");
        let mut app = Execution::new(Options {
            filename: "app.vela".into(),
            ..Default::default()
        });
        let entry_unit = String::from_utf8(app.compile_unit(&entry).unwrap()).unwrap();
        let p = host().link_units(&[entry_unit, unit]).unwrap();
        assert_eq!(
            host().run_script(&p, vec![]).unwrap().0,
            if name == "main" { 0 } else { 7 }
        );
    }
}
