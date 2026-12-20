//! The same verification blocks run in the CLI, Python and Rust APIs.
use serde_json::json;
use vela_core::{syntax::format_source, Error, Options, Vm};

fn check(source: &str, inputs: &[(&str, f64)]) -> Result<serde_json::Value, Error> {
    let mut vm = Vm::new(Options {
        check: true,
        params: inputs.iter().map(|&(k, x)| (k.into(), x)).collect(),
        ..Default::default()
    });
    let svg = vm.compile(source)?;
    Ok(vm.manifest(&svg)["verification"].clone())
}
fn fails(source: &str, code: &str) -> Error {
    let err = check(source, &[]).unwrap_err();
    assert_eq!(err.code, code, "{}", err.message);
    err
}

#[test]
fn inputs_are_checked_before_execution_and_defaults_must_witness_the_domain() {
    let src="!vela 0.8; !params (x:ℤ(-2,4]=0,y:ℝ[0,1)=.25) where {-1 ≤ x < 3; x+y<3;} svg{} !verify{x+y<3;}";
    assert_eq!(
        check(src, &[("x", 2.)]).unwrap()["parameters"],
        json!({"x":2.,"y":0.25})
    );
    for (k, v, code) in [
        ("x", -2., "E_DOMAIN"),
        ("x", 0.5, "E_DOMAIN"),
        ("y", 1., "E_DOMAIN"),
        ("x", 3., "E_PARAM"),
        ("z", 0., "E_PARAM"),
    ] {
        assert_eq!(check(src, &[(k, v)]).unwrap_err().code, code);
    }
    assert_eq!(
        check(&src.replace("]=0", "]=3"), &[("x", 0.)])
            .unwrap_err()
            .code,
        "E_PARAM"
    );
    fails(
        "!vela 0.8; !params(x:ℕ=0) where{x<0;} svg{circle $missing 1 1;}",
        "E_PARAM",
    );
    fails("!vela 0.8; !params(x=1) const x=2;svg{}", "E_NAME");
    fails("!vela 0.8; svg{} !params(x=1)", "E_PARSE");
}
#[test]
fn annotations_are_checked_at_binding_call_and_write_boundaries() {
    for body in [
        "const x:ℝ(0,2]=0;",
        "let n:ℕ=1;n--;n--;",
        "function f(n:ℕ=0):ℤ{return n;}const x=f(-1);",
        "function f():ℝ³{return [0,1];}const p=f();",
        "function f(n):ℕ[0,8]{return n;} for(let i=0;i<10;i++){f(i);}",
        "function f(n:ℝ²){return n;} const y=f([2,true]);",
    ] {
        fails(&format!("!vela 0.8;{body}svg{{}}"), "E_DOMAIN");
    }
    check(
        "!vela 0.7; function f(n:ℕ=2):ℝ²{return [n,1];}const x=f();svg{}",
        &[],
    )
    .unwrap();
}
#[test]
fn math_is_read_only_and_separate_from_javascript() {
    let src="!vela 0.8; const v=.1+.2;svg{} !verify { .1+.2=.3; v ≠ .3; -2^2=-4; (-1)%4=3; ∀ i:Fin(4),0 ≤ i < 4; ∃ j:Fin(3),j=2; }";
    assert_eq!(
        check(src, &[]).unwrap()["claims"].as_array().unwrap().len(),
        6
    );
    let src = "!vela 0.8; let c=0; function f(){c++;return c;} svg{} !verify{f()=1;c=0;}";
    let mut vm = Vm::new(Options::default());
    let svg = vm.compile(src).unwrap();
    assert_eq!(vm.warnings[0].code, "W_VERIFY_UNKNOWN");
    let report = vm.manifest(&svg);
    assert_eq!(report["verification"]["claims"][1]["status"], "proved");
    fails(src, "E_VERIFY_UNKNOWN");
    fails("!vela 0.8;svg{}!verify{1/0=2;}", "E_VERIFY_UNKNOWN");
}
#[test]
fn ideal_checks_the_family_and_only_reports_feasible_counterexamples() {
    let s = "!vela 0.8; !params(x:ℝ[-1,1]=1) const y=x*2; svg{} !verify ideal{y≥0;}";
    let err = fails(s, "E_VERIFY");
    assert_eq!(err.details["verification"]["witness"]["x"], -1);
    fails(
        &s.replace(" const", " where{x>0;} const"),
        "E_VERIFY_UNKNOWN",
    );
    check(&s.replace("y≥0", "y^2≥0"), &[]).unwrap();
    let bad = "!vela 0.8;!params(N:ℕ[3,8]=4) where{N≥4;}svg{}!verify ideal{N≠5;}";
    let typed = "!vela 0.8; !params(x:ℝ[-1,1]=.5) const y:ℝ[0,1]=x*2;svg{} !verify ideal {x≤1;}";
    let e = fails(typed, "E_VERIFY");
    assert_eq!(e.details["verification"]["witness"]["x"], -1);
    check(&typed.replace("x*2", "x**2"), &[]).unwrap();
    let e = fails(bad, "E_VERIFY");
    assert_eq!(e.details["verification"]["witness"]["N"], 5);
}
#[test]
fn mathematical_names_cannot_capture_shadowed_or_missing_js_values() {
    for declarations in [
        "let π=0; function f(){return π;}",
        "function f(){return π;}",
        "let sampleRate=2; function f(){return sampleRate;}",
        "const x=5; function f(){const x=x;return x;}",
        "let Math={PI:2}; function f(){return Math.PI;}",
    ] {
        let src = format!("!vela 0.8;{declarations}svg{{}}!verify ideal{{f()>3;}}");
        fails(&src, "E_VERIFY_UNKNOWN");
    }
    check(
        "!vela 0.8;function f(){return Math.PI;}svg{} !verify ideal {3<f()<4;}",
        &[],
    )
    .unwrap();
}

#[test]
fn rotation_lemmas_depend_on_the_actual_function() {
    let src = include_str!("../../../examples/verification/geometry.vela");
    let manifest = check(src, &[("N", 5.)]).unwrap();
    assert_eq!(manifest["claims"].as_array().unwrap().len(), 6);
    for (a, b) in [
        ("R*Math.sin", "2*R*Math.sin"),
        ("i/N", "2*i/N"),
        ("t/T", "t/(2*T)"),
        ("2*N", "N/2"),
    ] {
        let err = check(&src.replace(a, b), &[]).unwrap_err();
        assert!(
            matches!(err.code.as_str(), "E_VERIFY" | "E_VERIFY_UNKNOWN"),
            "{}",
            err.message
        );
    }
    for compact in [true, false] {
        let fmt = format_source(src, compact).unwrap();
        check(&fmt, &[]).unwrap();
    }
}
#[test]
fn interior_collision_is_located_in_encoded_svg() {
    let src = r#"!vela 0.8;
svg "-20 -20 40 40" width=40 height=40 {
    circle -10 0 1 id=a {animate cx dur=1s repeatCount=indefinite values="-10;10";}
    circle 0 0 1 id=b;
}
!verify artifact {separated("a","b");}"#;
    let err = fails(src, "E_VERIFY");
    let info = &err.details["verification"];
    assert_eq!(info["source"]["line"], 6);
    assert_eq!(info["witness"]["comparison"]["time_seconds"], 0.5);
    fails(
        &src.replace("id=b", "id=b transform=\"translate(20)\""),
        "E_VERIFY_UNKNOWN",
    );
    let at = src.replace(
        r#"separated("a","b")"#,
        r#"centerError("a",.25,-5,0)≤px(0)"#,
    );
    check(&at, &[]).unwrap();
    fails(&at.replace(".25", ".26"), "E_VERIFY");
}
#[test]
fn timing_model_and_hard_clipping_are_independent_of_output_quantization() {
    let e = fails(
        "!vela 0.8; svg{} !verify{frameError(.275,60)≤ms(1);}",
        "E_VERIFY",
    );
    assert!(e.message.contains("0.00833"));
    let mut vm = Vm::new(Options {
        check: true,
        clip: "hard".into(),
        ..Default::default()
    });
    let src =
        "!vela 0.8; svg{!sound 0 1ms $(t=>.8);!sound 1 1ms $(t=>.8);} !verify{mix.preClipPeak≤1;}";
    assert_eq!(vm.compile(src).unwrap_err().code, "E_VERIFY");
    let s="!vela 0.8;svg{!sound 3 1ms $(t=>.1);} !verify{event(0).track=3;} !verify artifact{wav.frames=48; wav.peak<1;}";
    check(s, &[]).unwrap();
    let mut vm = Vm::new(Options {
        check: true,
        svg_only: true,
        ..Default::default()
    });
    assert_eq!(vm.compile(s).unwrap_err().code, "E_VERIFY_UNKNOWN");
}
