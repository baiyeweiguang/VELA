use std::{cell::Cell, rc::Rc};
use vela_core::{
    frontend::format_source,
    program::{ExternRegistry, InstanceValue as V, ProgramInstance},
    Error, Execution, Options, Output, Program,
};

fn vm() -> Execution {
    Execution::new(Options {
        filename: "main.vela".into(),
        ..Default::default()
    })
}

fn number(v: &V) -> f64 {
    let V::Number(n) = v else { panic!("{v:?}") };
    *n
}

fn package(p: &Program) -> String {
    String::from_utf8(vm().run_program(Output::PROGRAM, p).unwrap()).unwrap()
}

fn run(p: &Program, registry: &ExternRegistry) -> Vec<u8> {
    let mut host = vm();
    host.set_externs(registry);
    host.run_script(p, vec![]).unwrap().1
}

#[test]
fn ordinary_slots_order_defaults_rest_and_values() {
    let src = r#"vela! 0.9;
import {println} from "std:io";
extern function add(a,b);
extern function sub(a,b);
extern function defaults(a,b=a+2);
extern function tail(first,...xs);
function plain(a,b=a+2){return a+b;}
function rest(first,...xs){return xs;}
function apply(f){return f(b:2,a:9);}
export function main(args){
  println(add(20,22));println(add(b:22,a:20));println(sub(b:2,a:9));
  let i=0;
  println(sub(b:++i,a:++i));println(i);println(apply(sub));
  println(defaults(20));println(plain(20));
  println(tail(0,20,22)[1]);println(rest(0,20,22)[1]);println(tail(0).length);
}"#;
    let mut r = ExternRegistry::default();
    for name in ["add", "defaults"] {
        r.register(name, 2, |_, a| Ok(V::Number(number(&a[0]) + number(&a[1]))))
            .unwrap();
    }
    r.register("sub", 2, |_, a| {
        Ok(V::Number(number(&a[0]) - number(&a[1])))
    })
    .unwrap();
    r.register("tail", 2, |_, a| Ok(a[1].clone())).unwrap();
    for s in [
        src.to_owned(),
        format_source(src, false).unwrap(),
        format_source(src, true).unwrap(),
    ] {
        let p = vm().prepare(&s).unwrap();
        let loaded = vm().load_program(&package(&p)).unwrap();
        for program in [&p, &loaded] {
            assert_eq!(run(program, &r), b"42\n42\n7\n1\n2\n7\n42\n42\n22\n22\n0\n");
        }
    }
}

#[test]
fn visual_submission_and_identity() {
    let src = r#"vela! 0.9;
import {assert} from "std:error";
extern function Echo(value);
const dot=fragment {circle! 1 2 3;};
const same=Echo(dot);
assert(&same==&dot,"identity");
svg! {emit! $same key=left; Echo! value=$dot key=right;}"#;
    let mut r = ExternRegistry::default();
    r.register("Echo", 1, |_, a| Ok(a[0].clone())).unwrap();
    let p = vm().prepare(src).unwrap();
    for program in [&p, &vm().load_program(&package(&p)).unwrap()] {
        let mut host = vm();
        host.set_externs(&r);
        let xml = String::from_utf8(host.run_program(Output::SVG, program).unwrap()).unwrap();
        assert_eq!(xml.matches("<circle").count(), 2, "{xml}");
    }
}

#[test]
fn preflight_is_atomic_even_for_unused_imports() {
    let mut compiler = vm();
    compiler.options.modules.insert(
        "lib.vela".into(),
        "vela! 0.9; export extern function unused(x);".into(),
    );
    let p = compiler
        .prepare(
            r#"vela! 0.9;import {unused as alias} from lib;
extern function effect();const init=effect();export function main(){}"#,
        )
        .unwrap();
    let hits = Rc::new(Cell::new(0));
    for mode in 0..3 {
        let mut reg = ExternRegistry::default();
        let count = hits.clone();
        reg.register("effect", 0, move |_, _| {
            count.set(count.get() + 1);
            Ok(V::Undefined)
        })
        .unwrap();
        reg.register("unused", 1, |_, _| unreachable!()).unwrap();
        if mode > 0 {
            let writable: &[&str] = if mode == 2 { &["wrong"] } else { &[] };
            reg.register_in(
                "lib.vela",
                "unused",
                mode - 1,
                writable,
                |_, _| unreachable!(),
            )
            .unwrap();
        }
        let mut host = vm();
        host.set_externs(&reg);
        let error = host.run_script(&p, vec![]).unwrap_err();
        assert_eq!(
            error.code,
            if mode == 0 {
                "E_BINDING"
            } else {
                "E_SIGNATURE"
            }
        );
        assert_eq!(error.file, Some(1));
        assert_eq!(error.at, "vela! 0.9; export ".len());
        assert!(error.message.contains("lib.vela::unused"));
        assert_eq!(hits.get(), 0);
    }
}

#[test]
fn lexical_conflicts_and_registration() {
    for bad in [
        "extern function f(a){}",
        "extern function f(a)",
        "extern function f(x,x);",
        "extern function f();function f(){}",
        "const f=2;extern function f();",
        "extern function f();extern function f();",
    ] {
        assert!(vm().prepare(&format!("vela! 0.9;{bad}")).is_err(), "{bad}");
    }
    let mut reg = ExternRegistry::default();
    reg.register("f", 1, |_, _| Ok(V::Number(1.))).unwrap();
    assert_eq!(
        reg.register("f", 1, |_, _| unreachable!())
            .unwrap_err()
            .code,
        "E_BINDING"
    );
    let p=vm().prepare("vela! 0.9;export extern function f(x);export function g(){function f(){return 7;}return f();}").unwrap();
    let mut a = ProgramInstance::with_externs(&p, Options::default(), usize::MAX, &reg).unwrap();
    let mut other = ExternRegistry::default();
    other.register("f", 1, |_, _| Ok(V::Number(2.))).unwrap();
    let mut b = ProgramInstance::with_externs(&p, Options::default(), usize::MAX, &other).unwrap();
    assert_eq!(number(&a.call("f", &[], 0.).unwrap()), 1.);
    assert_eq!(number(&b.call("f", &[], 0.).unwrap()), 2.);
    a.reset().unwrap();
    assert_eq!(number(&a.call("f", &[], 0.).unwrap()), 1.);
    assert_eq!(number(&a.call("g", &[], 0.).unwrap()), 7.);
    assert!(ProgramInstance::new(&p, Options::default(), usize::MAX).is_err());
}

#[test]
fn original_module_survives_units_aliases_reexports_and_offline_load() {
    use std::fs;
    let files = [
        (
            "main.vela",
            r#"vela! 0.9;import {println} from "std:io";import {forward as fa} from "./barrel.vela";import {f as fb} from "./b.vela";
export function main(){println(fa(3));println(fb(3));}"#,
        ),
        (
            "barrel.vela",
            r#"vela! 0.9;import {f as original} from "./a.vela";export const forward=original;"#,
        ),
        ("a.vela", "vela! 0.9;export extern function f(x);"),
        ("b.vela", "vela! 0.9;export extern function f(x);"),
    ];
    let dir = std::env::temp_dir().join(format!("vela-e1-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut units = vec![];
    for (name, source) in files {
        fs::write(dir.join(name), source).unwrap();
        let mut compiler = vm();
        compiler.options.filename = name.into();
        units.push(String::from_utf8(compiler.compile_unit(source).unwrap()).unwrap());
    }
    let mut compiler = vm();
    compiler.options.module_root = Some(dir.clone());
    compiler.options.filename = dir.join("main.vela").to_string_lossy().into_owned();
    let direct = compiler.prepare(files[0].1).unwrap();
    let bytes = compiler.run_program(Output::PROGRAM, &direct).unwrap();
    fs::remove_dir_all(&dir).unwrap();
    let linked = vm().link_units(&units).unwrap();
    let pkg = package(&linked);
    assert_eq!(bytes, pkg.as_bytes());
    assert_eq!(package(&direct), pkg);
    let loaded = vm().load_program(&pkg).unwrap();
    let mut r = ExternRegistry::default();
    for (name, delta) in [("a.vela", 1.), ("b.vela", -1.)] {
        r.register_in(name, "f", 1, &[], move |_, a| {
            Ok(V::Number(number(&a[0]) + delta))
        })
        .unwrap();
    }
    for p in [&direct, &linked, &loaded] {
        assert_eq!(run(p, &r), b"4\n2\n");
    }
    let mut fail = ExternRegistry::default();
    fail.register_in("a.vela", "f", 1, &[], |_, _| {
        Err(Error::new(0, "E_HOST", "upstream"))
    })
    .unwrap();
    fail.register_in("b.vela", "f", 1, &[], |_, _| unreachable!())
        .unwrap();
    let mut host = vm();
    host.set_externs(&fail);
    let err = host.run_script(&loaded, vec![]).unwrap_err();
    assert_eq!(err.file, Some(0));
    assert_eq!(err.at, files[0].1.find("(3)").unwrap());
    assert!(err.message.contains("a.vela::f") && err.message.contains("upstream"));
    assert_eq!(err.stack.last().unwrap().0, "f");
}

#[test]
fn invalid_named_calls_never_enter_the_host() {
    for (args, code) in [
        ("a:side(),a:side()", "E_DUP_ATTR"),
        ("bad:side()", "E_FRAGMENT"),
    ] {
        let src = format!(
            "vela! 0.9;extern function f(a);extern function side();export function main(){{f({args});}}"
        );
        let mut r = ExternRegistry::default();
        r.register("side", 0, |_, _| {
            panic!("invalid arguments must be checked before evaluation")
        })
        .unwrap();
        r.register("f", 1, |_, _| unreachable!()).unwrap();
        let mut host = vm();
        host.set_externs(&r);
        let err = host
            .prepare(&src)
            .and_then(|p| host.run_script(&p, vec![]))
            .unwrap_err();
        assert_eq!(err.code, code);
        assert_eq!(
            err.at,
            src.rfind(if code == "E_DUP_ATTR" {
                "a:side"
            } else {
                "bad:side"
            })
            .unwrap()
        );
    }
}

#[test]
fn archive_has_no_registration_or_effect_and_cached_calls_still_run() {
    let src = "vela! 0.9;extern function next(x);function invoke(){return next(1);}export function read(){return invoke();}";
    let mut reg = ExternRegistry::default();
    let hits = Rc::new(Cell::new(0));
    let calls = hits.clone();
    reg.register("next", 1, move |_, _| {
        calls.set(calls.get() + 1);
        Ok(V::Number(calls.get() as f64))
    })
    .unwrap();
    let mut compiler = vm();
    compiler.set_externs(&reg);
    let p = compiler.prepare(src).unwrap();
    assert_eq!(
        compiler.run_program(Output::PROGRAM, &p).unwrap(),
        package(&p).as_bytes()
    );
    assert_eq!(hits.get(), 0);
    let dir = std::env::temp_dir().join(format!("vela-e1-cache-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let options = Options {
        cache: Some(dir.clone()),
        ..Default::default()
    };
    let mut i = ProgramInstance::with_externs(&p, options, usize::MAX, &reg).unwrap();
    for n in 1..=5 {
        assert_eq!(number(&i.call("read", &[], 0.).unwrap()), n as f64);
    }
    i.close();
    std::fs::remove_dir_all(dir).unwrap();
}
