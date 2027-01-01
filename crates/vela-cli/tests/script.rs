//! The process status, stdout and stderr are separate parts of the script API.
use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn invoke(dir: &Path, args: &[&str], status: i32) -> Vec<u8> {
    let out = Command::new(env!("CARGO_BIN_EXE_vela"))
        .current_dir(dir)
        .env("PATH", "")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(status), "{args:?}: {out:?}");
    assert!(out.stderr.is_empty(), "{args:?}: {out:?}");
    out.stdout
}

#[test]
fn source_and_both_link_paths_preserve_argv_without_installed_tools_or_sources() {
    let project = tempfile::tempdir().unwrap();
    let dir = project.path();
    let files = [
        (
            "script",
            r#"vela! 0.9;
import {println as line} from "std:io";
import {format} from helper;
export function main(args){line(format(args));return args.length;}"#,
        ),
        (
            "helper",
            r#"vela! 0.7;
export function main(){return missing;}
export function format(xs){return JSON.stringify(xs);}"#,
        ),
    ];
    for (name, text) in files {
        fs::write(dir.join(format!("{name}.vela")), text).unwrap();
    }
    let args = [
        "one", "two", "", "a b", "雪🌿", "--help", "--", "\"\\\n", "$x",
    ];
    let run = |name| {
        let bytes = invoke(
            dir,
            &[&["run", name, "--"][..], &args].concat(),
            args.len() as i32,
        );
        assert_eq!(
            String::from_utf8(bytes).unwrap(),
            format!("{}\n", serde_json::json!(args))
        );
    };
    run("script.vela");
    assert!(invoke(dir, &["check", "script.vela"], 0).is_empty());
    assert!(invoke(dir, &["build", "script.vela"], 0).is_empty());
    for (name, _) in files {
        let src = format!("{name}.vela");
        let unit = format!("{name}.vprog");
        assert!(invoke(dir, &["build", "--unit", &src, "-o", &unit], 0).is_empty());
        fs::remove_file(dir.join(src)).unwrap();
    }
    assert!(invoke(
        dir,
        &["link", "script.vprog", "helper.vprog", "-o", "app.vprog"],
        0
    )
    .is_empty());
    assert_eq!(
        fs::read(dir.join("build/script.vprog")).unwrap(),
        fs::read(dir.join("app.vprog")).unwrap()
    );
    for name in ["build/script.vprog", "app.vprog"] {
        assert!(invoke(dir, &["check", name], 0).is_empty());
        run(name);
    }
}

fn cli(args: &[&str], src: &str) -> (i32, Vec<u8>, Vec<u8>) {
    vela_cli::execute(args.iter().map(|s| s.to_string()).collect(), src.as_bytes())
}

#[test]
fn documented_scripts_run_with_standard_imports_only() {
    // Plain vela blocks are SVG examples. Run the script blocks independently.
    for guide in [
        include_str!("../../../docs/usage.md"),
        include_str!("../../../docs/usage_CN.md"),
    ] {
        let src = guide
            .split_once("```vela run")
            .unwrap()
            .1
            .trim_start()
            .split_once("```")
            .unwrap()
            .0;
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("script.vela");
        fs::write(&input, src).unwrap();
        let expected = (0, b"one two\n".to_vec(), vec![]);
        let args = ["run", "--", "one", "two"];
        assert_eq!(cli(&args, src), expected);
        let build = ["build", input.to_str().unwrap(), "--no-imports", "-o", "-"];
        let (code, bytes, err) = cli(&build, "");
        assert_eq!((code, err), (0, vec![]));
        fs::remove_file(input).unwrap();
        assert_eq!(cli(&args, std::str::from_utf8(&bytes).unwrap()), expected);
    }
}

fn failure(args: &[&str], src: &str) -> Value {
    let (status, out, err) = cli(&[args, &["--json-errors"]].concat(), src);
    assert_eq!(status, 1, "{src}: {}", String::from_utf8_lossy(&err));
    assert!(out.is_empty(), "{out:?}");
    serde_json::from_slice(&err).unwrap()
}

#[test]
fn only_the_exported_entry_function_can_start_a_script() {
    for body in [
        "svg!;",
        "function main(){}",
        "export function other(){}",
        "export const main=()=>0;",
        "export macro main(){}",
        "export function main(){ fragment {} }",
        "export function main(){} svg!;",
    ] {
        assert_eq!(
            failure(&["run"], &format!("vela! 0.9;{body}"))["code"],
            "E_MODULE"
        );
    }
    let duplicate = failure(
        &["run"],
        "vela! 0.9;export function main(){}\nexport function main(){}",
    );
    assert_eq!(duplicate["code"], "E_NAME");
    assert_eq!(duplicate["line"], 2);
    let src = "vela! 0.9;export function main(){return 255;}";
    assert_eq!(cli(&["run"], src), (255, vec![], vec![]));
    assert_eq!(cli(&["run", "-", "arg"], src).0, 2);
    assert!(vela_cli::needs_stdin(vec![
        "run".into(),
        "--".into(),
        "a".into()
    ]));
    assert!(vela_cli::arguments(vec!["run".into(), "absent.vela".into()]).is_none());
}

#[test]
fn output_is_staged_until_status_and_budgets_are_valid() {
    let script = |body: &str| {
        format!(
            r#"vela! 0.9;import {{println}} from "std:io";
export function main(args){{println("雪");{body}}}"#
        )
    };
    for body in ["", "return;", "return undefined;", "return 0;"] {
        assert_eq!(
            cli(&["run", "--max-output", "4"], &script(body)),
            (0, "雪\n".as_bytes().to_vec(), vec![])
        );
    }
    for v in [
        "-1", "256", ".5", "0/0", "1/0", "null", "true", "\"1\"", "[]",
    ] {
        let err = failure(&["run"], &script(&format!("return {v};")));
        assert_eq!(err["code"], "E_TYPE");
        assert_eq!(err["line"], 2);
    }
    let src = script("println(args.length);");
    assert_eq!(
        cli(&["run"], &src),
        (0, "雪\n0\n".as_bytes().to_vec(), vec![])
    );
    assert_eq!(failure(&["run"], &script("println();"))["code"], "E_TYPE");
    assert_eq!(
        failure(&["run"], &script("println(1,2);"))["code"],
        "E_TYPE"
    );
    assert_eq!(
        failure(&["run"], &format!("{src}verify! ideal{{1=2;}}"))["code"],
        "E_VERIFY"
    );
    for (limit, value) in [
        ("steps", "0"),
        ("allocation", "1"),
        ("depth", "0"),
        ("output", "5"),
    ] {
        let err = failure(&["run", &format!("--max-{limit}"), value], &src);
        assert_eq!(err["budget"]["metric"], limit);
    }
    for limit in ["array", "string"] {
        let (code, out, err) = cli(
            &[
                "run",
                "--json-errors",
                &format!("--max-{limit}"),
                "1",
                "--",
                "🪁",
                "b",
            ],
            &src,
        );
        assert_eq!((code, out), (1, vec![]));
        assert_eq!(
            serde_json::from_slice::<Value>(&err).unwrap()["budget"]["metric"],
            limit
        );
    }
}

#[test]
fn module_errors_retain_the_source_and_call_chain_after_build() {
    let project = tempfile::tempdir().unwrap();
    let dir = dunce::canonicalize(project.path()).unwrap();
    let entry = dir.join("entry.vela");
    let dep = dir.join("helper.vela");
    let archive = dir.join("script.vprog");
    fs::write(
        &entry,
        "vela! 0.9;import {f} from helper;\nexport function main(){f();}",
    )
    .unwrap();
    let helper =
        "vela! 0.9;import {println as log} from \"std:io\";\nexport function f(){log(42);}";
    fs::write(&dep, format!("{helper}\nconst x=f();")).unwrap();
    for command in ["check", "run"] {
        let err = failure(&[command, entry.to_str().unwrap()], "");
        assert_eq!(err["code"], "E_MODULE");
        assert_eq!(err["calls"][0]["name"], "f");
        assert!(err["file"].as_str().unwrap().ends_with("helper.vela"));
    }
    fs::write(&dep, helper).unwrap();
    assert!(invoke(&dir, &["build", "entry.vela", "-o", "script.vprog"], 0).is_empty());
    let budget = |path: &Path| failure(&["run", path.to_str().unwrap(), "--max-output", "2"], "");
    let expected = budget(&entry);
    fs::remove_file(entry).unwrap();
    fs::remove_file(dep).unwrap();
    let err = budget(&archive);
    assert_eq!(expected, err);
    assert_eq!(err["budget"]["used"], 3);
    assert_eq!(err["line"], 2);
    assert_eq!(err["imports"][0]["line"], 1);
    assert_eq!(err["calls"][0]["name"], "main");
    assert_eq!(err["calls"][1]["name"], "f");
}

#[test]
fn run_has_no_node_or_media_file_access() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("entry.vela");
    for (module, code) in [
        ("./missing.js", "E_IMPORT_PATH"),
        ("std:audio", "E_AUDIO_DISABLED"),
        ("std:image", "E_IMAGE_DISABLED"),
        ("std:io", "E_EXPORT"),
    ] {
        fs::write(
            &input,
            format!(
                r#"vela! 0.9;import {{read}} from "{module}";
export function main(){{read("./missing");}}"#
            ),
        )
        .unwrap();
        assert_eq!(failure(&["run", input.to_str().unwrap()], "")["code"], code);
    }
}

#[test]
fn no_implicit_output_or_launch() {
    let src = r#"vela! 0.9;import {println} from "std:io";
export function main(){println("only on run");return missing;}"#;
    let (code, archive, err) = cli(&["build"], src);
    assert_eq!((code, err), (0, vec![]));
    for input in [src, std::str::from_utf8(&archive).unwrap()] {
        assert_eq!(cli(&["check"], input), (0, vec![], vec![]));
        assert_eq!(failure(&["export"], input)["code"], "E_MODULE");
        assert_eq!(
            failure(&["export", "--start", "0"], input)["code"],
            "E_MODULE"
        );
        assert_eq!(failure(&["run"], input)["code"], "E_NAME");
    }
    let scene = format!("{src}\nsvg!;");
    assert_eq!(
        cli(&["export"], &scene),
        cli(&["export"], "vela! 0.9;svg!;")
    );
    for cmd in ["check", "export", "run"] {
        let initialized = format!("{src}\nconst x=println(0);");
        assert_eq!(failure(&[cmd], &initialized)["code"], "E_MODULE");
    }
    assert_eq!(
        failure(&["export"], &format!("{scene} const x=println(0);"))["code"],
        "E_MODULE"
    );
}

#[test]
fn extern_builds_and_links_without_a_cli_host() {
    let project = tempfile::tempdir().unwrap();
    let dir = project.path();
    let src = r#"vela! 0.9;extern function add(a,b);export function main(){return add(20,22);}"#;
    fs::write(dir.join("main.vela"), src).unwrap();
    invoke(dir, &["build", "main.vela"], 0);
    invoke(
        dir,
        &["build", "--unit", "main.vela", "-o", "main.vprog"],
        0,
    );
    fs::remove_file(dir.join("main.vela")).unwrap();
    invoke(dir, &["link", "main.vprog", "-o", "app.vprog"], 0);
    let pkg = fs::read_to_string(dir.join("app.vprog")).unwrap();
    assert_eq!(
        pkg,
        fs::read_to_string(dir.join("build/main.vprog")).unwrap()
    );
    for input in [src, &pkg] {
        assert_eq!(failure(&["run"], input)["code"], "E_BINDING");
    }
}
