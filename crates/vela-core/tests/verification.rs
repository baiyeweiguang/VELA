//! The same verification blocks run in the CLI, Python and Rust APIs.
use serde_json::json;
use vela_core::{frontend::format_source, Error, Execution, Options};

fn check(source: &str, inputs: &[(&str, f64)]) -> Result<serde_json::Value, Error> {
    let mut vm = Execution::new(Options {
        check: true,
        params: inputs.iter().map(|&(k, x)| (k.into(), x)).collect(),
        ..Default::default()
    });
    let svg = verify_fixture(&mut vm, source)?;
    Ok(vm.manifest(&svg)["verification"].clone())
}
// Some tests provide an independently delivered SVG between the declarations
// and the claims. Only the VELA declarations and contracts enter the compiler.
fn verify_fixture(vm: &mut Execution, source: &str) -> Result<Vec<u8>, Error> {
    if let Some(start) = source.find("<svg ") {
        let end = source.find("</svg>").unwrap() + 6;
        let xml = &source.as_bytes()[start..end];
        let code = format!("{}svg!;{}", &source[..start], &source[end..]);
        vm.compile(vela_core::Output::EXPORT, &code)?;
        vm.verify_delivery(Some(xml), None)?;
        Ok(xml.to_vec())
    } else {
        vm.compile(vela_core::Output::SVG, source)
    }
}
fn format_fixture(source: &str, compact: bool) -> String {
    let begin = source.find("<svg ").unwrap();
    let end = source.find("</svg>").unwrap() + 6;
    let code = format!("{}svg!;{}", &source[..begin], &source[end..]);
    format_source(&code, compact)
        .unwrap()
        .replace("svg!;", &source[begin..end])
}
fn fails(source: &str, code: &str) -> Error {
    let err = check(source, &[]).unwrap_err();
    assert_eq!(err.code, code, "{}", err.message);
    err
}

#[test]
fn inputs_are_checked_before_execution_and_defaults_must_witness_the_domain() {
    let src="vela! 0.8; params! (x:ℤ(-2,4]=0,y:ℝ[0,1)=.25) where {-1 ≤ x < 3; x+y<3;} svg!{} verify!{x+y<3;}";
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
        "vela! 0.8; params!(x:ℕ=0) where{x<0;} svg!{circle! $missing 1 1;}",
        "E_PARAM",
    );
    fails("vela! 0.8; params!(x=1) const x=2;svg!{}", "E_NAME");
    fails("vela! 0.8; svg!{} params!(x=1)", "E_PARSE");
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
        fails(&format!("vela! 0.8;{body}svg!{{}}"), "E_DOMAIN");
    }
    check(
        "vela! 0.7; function f(n:ℕ=2):ℝ²{return [n,1];}const x=f();svg!{}",
        &[],
    )
    .unwrap();
}
#[test]
fn math_is_read_only_and_separate_from_javascript() {
    let src="vela! 0.8; const v=.1+.2;svg!{} verify! { .1+.2=.3; v ≠ .3; -2^2=-4; (-1)%4=3; ∀ i:Fin(4),0 ≤ i < 4; ∃ j:Fin(3),j=2; }";
    assert_eq!(
        check(src, &[]).unwrap()["claims"].as_array().unwrap().len(),
        6
    );
    let src = "vela! 0.8; let c=0; function f(){c++;return c;} svg!{} verify!{f()=1;c=0;}";
    let mut vm = Execution::new(Options::default());
    let svg = vm.compile(vela_core::Output::SVG, src).unwrap();
    assert_eq!(vm.trace.warnings[0].code, "W_VERIFY_UNKNOWN");
    let report = vm.manifest(&svg);
    assert_eq!(report["verification"]["claims"][1]["status"], "proved");
    fails(src, "E_VERIFY_UNKNOWN");
    fails("vela! 0.8;svg!{}verify!{1/0=2;}", "E_VERIFY_UNKNOWN");
}
#[test]
fn ideal_checks_the_family_and_only_reports_feasible_counterexamples() {
    let s = "vela! 0.8; params!(x:ℝ[-1,1]=1) const y=x*2; svg!{} verify! ideal{y≥0;}";
    let err = fails(s, "E_VERIFY");
    assert_eq!(err.details["verification"]["witness"]["x"], -1);
    check(&s.replace(" const", " where{x>0;} const"), &[]).unwrap();
    check(&s.replace("y≥0", "y^2≥0"), &[]).unwrap();
    let bad = "vela! 0.8;params!(N:ℕ[3,8]=4) where{N≥4;}svg!{}verify! ideal{N≠5;}";
    let typed = "vela! 0.8; params!(x:ℝ[-1,1]=.5) const y:ℝ[0,1]=x*2;svg!{} verify! ideal {x≤1;}";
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
        let src = format!("vela! 0.8;{declarations}svg!{{}}verify! ideal{{f()>3;}}");
        fails(&src, "E_VERIFY_UNKNOWN");
    }
    check(
        "vela! 0.8;function f(){return Math.PI;}svg!{} verify! ideal {3<f()<4;}",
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
fn ordinary_array_arithmetic_cannot_prove_vector_claims() {
    let src = "vela! 0.8;function add(n:ℕ[1,2]):ℝ²{return [n,1]+[1,2];}
        svg!{} verify! ideal {add(1)=vector(2,3);}";
    fails(src, "E_VERIFY_UNKNOWN");
    fails(
        &src.replace("add(1)=vector(2,3)", "1=1"),
        "E_VERIFY_UNKNOWN",
    );
    fails(&src.replace("svg!{}", "const p=add(1); svg!{}"), "E_DOMAIN");
    let indexed = "vela! 0.8;function f(){return +([2]+[3])[0];}
        const x=f(); svg!{} verify!{x=2;} verify! ideal{f()=5;}";
    fails(indexed, "E_VERIFY_UNKNOWN");
    let diff = "vela! 0.8;function f(){return [9]-[3];}
        const x=f(); svg!{} verify!{x=6;} verify! ideal{f()=vector(6);}";
    fails(diff, "E_VERIFY_UNKNOWN");
    check(
        "vela! 0.8; svg!{} verify! ideal{
        vector(1,2)+vector(2,3)=vector(3,5);
        vector(1,2)-vector(2,3)=vector(-1,-1);}",
        &[],
    )
    .unwrap();

    // The symbolic chord lemma is also restricted to mathematical subtraction.
    let src = include_str!("../../../examples/verification/geometry.vela")
        .replace(
            "verify! ideal",
            "function delta(i,j,t){return pos(i,t)-pos(j,t);} verify! ideal",
        )
        .replace("pos(i,t) - pos(j,t)", "delta(i,j,t)");
    fails(&src, "E_VERIFY_UNKNOWN");
}

#[test]
fn component_witnesses_use_signed_argument_values() {
    let src = "vela! 0.8;function bad(n:ℕ[10,12]):ℝ[0,1]{return n-10;}
        svg!{} verify! ideal{1=1;}";
    let e = fails(src, "E_VERIFY");
    let w = &e.details["verification"]["witness"];
    assert_eq!(w["bad.n"], 12);
    assert_eq!(w["replayed"], true);
    assert_eq!(w["comparison"]["actual"], 2);
    let src = "vela! 0.8;function bad(n:ℤ(-10,-7],k:ℕ[2,4)):ℝ[0,2]{return n+k+7;}
        svg!{} verify! ideal{1=1;}";
    let e = fails(src, "E_VERIFY");
    let w = &e.details["verification"]["witness"];
    assert_eq!(w["bad.n"], -7);
    assert_eq!(w["bad.k"], 3);
    assert_eq!(w["comparison"]["actual"], 3);
}

#[test]
fn mixed_component_domains_are_independent_of_argument_order() {
    for params in ["n:ℤ[-1,0],t:ℝ[0,1]", "t:ℝ[0,1],n:ℤ[-1,0]"] {
        let src = format!(
            "vela! 0.8;function f({params}):ℝ[-1,0]{{return n+t-t;}}
            svg!{{}} verify! ideal{{1=1;}}"
        );
        check(&src, &[]).unwrap();
        let e = fails(&src.replace("n+t-t", "n+t+t"), "E_VERIFY");
        let w = &e.details["verification"]["witness"];
        assert_eq!(w["f.n"], 0);
        assert_eq!(w["exact"]["f.t"], "1/4");
        assert_eq!(w["comparison"]["actual"], "0.5");
    }
    // Sorting proof binders must not reorder arguments passed to the function.
    check(
        "vela! 0.8;function g(n:ℕ[2,3],t:ℝ(0,1),k:ℤ[-2,-1]):ℝ[0,2]{
        return n+k+t-t;} svg!{} verify! ideal{1=1;}",
        &[],
    )
    .unwrap();
}

#[test]
fn trajectory_search_continues_after_inconclusive_bounds() {
    let src = r###"vela! 0.8;
function f(t){return [t+64*t*(1-t)**5*(.5-t),0];}
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20" width="20" height="20">
    <circle cx="0" cy="0" r="1" id="a">
    <animate attributeName="cx" dur="1s" repeatCount="indefinite" values="0;0"/>
    </circle>
    </svg>
verify! artifact {trajectoryError("a",f)≤px(.99999999999);}"###;
    // Boundary probes all miss the peak in the first half of the cycle.
    for keys in ["0;0", "0;0;0;0;0"] {
        let e = fails(&src.replace("0;0", keys), "E_VERIFY");
        let w = &e.details["verification"]["witness"]["comparison"];
        assert_eq!(w["time"], "1/4");
        assert_eq!(w["lower_user_units"], "307/256");
    }
    let touching = src
        .replace("t+64*t*(1-t)**5*(.5-t)", "1+t*(1-t)*(t-.6)")
        .replace(".99999999999", "1");
    // An unresolved bound at zero must not hide a violation in the other
    // half, whether or not there is a keyframe at the midpoint.
    for keys in ["0;0", "0;0;0"] {
        let e = fails(&touching.replace("0;0", keys), "E_VERIFY");
        assert_eq!(
            e.details["verification"]["witness"]["comparison"]["time"],
            "3/4"
        );
    }
    // Without a witness the unresolved interval still blocks the proof.
    let e = fails(
        &touching.replace("1+t*(1-t)*(t-.6)", "1-t*(1-t)"),
        "E_VERIFY_UNKNOWN",
    );
    assert_eq!(
        e.details["verification"]["diagnostic"]["kind"],
        "subdivision_depth"
    );
    fails(
        &src.replace("t+64*t*(1-t)**5*(.5-t)", "t"),
        "E_VERIFY_UNKNOWN",
    );
}

#[test]
fn repeating_motion_has_no_witness_at_the_excluded_endpoint() {
    let src = r###"vela! 0.8;
function origin(t){return [0,0];}
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20" width="20" height="20">
    <circle cx="0" cy="0" r="1" id="a">
    <animate attributeName="cx" dur="1s" repeatCount="indefinite" values="0;4;8" keyTimes="0;.2;1"/>
    </circle>
    <circle cx="10" cy="0" r="1" id="b"/>
    </svg>
verify! artifact {separated("a","b"); centerError("a",1,0,0)≤px(0);}"###;
    check(src, &[]).unwrap();
    check(&src.replace("\"a\",\"b\"", "\"b\",\"a\""), &[]).unwrap();
    // The same distance at an interior knot, a plateau or the reset does count.
    for (values, time) in [("0;8;4", "1/5"), ("0;8;8", "1/5"), ("8;4;0", "0")] {
        let e = fails(&src.replace("0;4;8", values), "E_VERIFY");
        assert_eq!(
            e.details["verification"]["witness"]["comparison"]["time"],
            time
        );
    }
    // Verify each reported time independently against the final linear segment.
    for claim in [
        r#"separated("a","b",.01)"#,
        r#"radialError("a",0)≤px(7.99)"#,
        r#"radialError("a",10)≤px(7.99)"#,
        r#"trajectoryError("a",origin)≤px(7.99)"#,
    ] {
        let mut s = src.replace(r#"separated("a","b")"#, claim);
        let decreasing = claim.contains(",10)");
        if decreasing {
            s = s.replace("0;4;8", "10;6;2");
        }
        let e = fails(&s, "E_VERIFY");
        let w = &e.details["verification"]["witness"]["comparison"];
        let t = w["time_seconds"].as_f64().unwrap();
        assert!(t < 1. && 3. + 5. * t > 7.99, "{w}");
        if let Some(d) = w["distance_approx"].as_f64() {
            let x = 3. + 5. * t;
            let expected = if decreasing || claim.starts_with("separated") {
                10. - x
            } else {
                x
            };
            assert!((d - expected).abs() < 1e-10, "{w}");
        }
    }
}

#[test]
fn interior_collision_is_located_in_encoded_svg() {
    let src = r###"vela! 0.8;
<svg xmlns="http://www.w3.org/2000/svg" viewBox="-20 -20 40 40" width="40" height="40">
    <circle cx="-10" cy="0" r="1" id="a">
    <animate attributeName="cx" dur="1s" repeatCount="indefinite" values="-10;10"/>
    </circle>
    <circle cx="0" cy="0" r="1" id="b"/>
    </svg>
verify! artifact {separated("a","b");}"###;
    let err = fails(src, "E_VERIFY");
    let info = &err.details["verification"];
    assert_eq!(info["source"]["line"], 3);
    assert_eq!(info["witness"]["comparison"]["time_seconds"], 0.5);
    // The delivered transform moves b outside the swept disk. A nonuniform
    // scale instead takes it outside the exact circle profile.
    check(
        &src.replace(r##"id="b""##, r##"id="b" transform="translate(20)""##),
        &[],
    )
    .unwrap();
    fails(
        &src.replace(r##"id="b""##, r##"id="b" transform="scale(1 2)""##),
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
        "vela! 0.8; svg!{} verify!{frameError(.275,60)≤ms(1);}",
        "E_VERIFY",
    );
    assert!(e.message.contains("0.00833"));
}

#[cfg(feature = "media")]
#[test]
fn hard_clipping_is_independent_of_output_quantization() {
    let mut vm = Execution::new(Options {
        check: true,
        clip: "hard".into(),
        ..Default::default()
    });
    let src =
        "vela! 0.8; import {pcm} from \"std:audio\"; svg!{sound! $(pcm(.001,t=>.8)) track=0;sound! $(pcm(.001,t=>.8)) track=1;} verify!{mix.preClipPeak≤1;}";
    assert_eq!(verify_fixture(&mut vm, src).unwrap_err().code, "E_VERIFY");
    let s="vela! 0.8; import {pcm} from \"std:audio\";svg!{sound! $(pcm(.001,t=>.1)) track=3;} verify!{event(0).track=3;} verify! artifact{wav.frames=48; wav.peak<1;}";
    check(s, &[]).unwrap();
    let mut vm = Execution::new(Options {
        check: true,
        svg_only: true,
        ..Default::default()
    });
    assert_eq!(
        vm.compile(vela_core::Output::SVG, s).unwrap_err().code,
        "E_VERIFY_UNKNOWN"
    );
}

#[test]
#[cfg(feature = "media")]
fn instance_facts_and_wav_samples_are_checked_in_their_own_scope() {
    let src = r#"vela! 0.8; import {pcm} from "std:audio";
const a=[2,3];
svg!{circle! 0 0 1 id=dot; sound! $(pcm(.001,t=>.5)) track=2;}
verify! {
  svg.count("circle")=1; svg.has("dot"); svg.unresolved=svg.duplicateIds=0;
  a.length=2; a[0]=2; event(0).selected; event(0).endFrame=48;
  mix.peakFrame=mix.peakChannel=0;
}
verify! artifact{wav.channels=2; wav.sample(47,1)=.5;}"#;
    check(src, &[]).unwrap();
    fails(&src.replace("47,1", "48,1"), "E_VERIFY_UNKNOWN");
    fails(&src.replace("a[0]", "a[3]"), "E_VERIFY_UNKNOWN");
    fails(&src.replace("=2; a[0]", "=3; a[0]"), "E_VERIFY");
}

#[test]
#[cfg(feature = "media")]
fn identical_pcm_can_have_different_process_verdicts() {
    let src =
        "vela! 0.8; import {pcm} from \"std:audio\"; svg!{sound! $(pcm(.001,t=>1)) track=2;} verify! artifact{wav.sample(1,1)=32767/32768;}";
    let clipped = src.replace("=>1", "=>1.5");
    let run = |code: &str| {
        let mut vm = Execution::new(Options {
            check: true,
            clip: "hard".into(),
            ..Default::default()
        });
        let bytes = vm.compile(vela_core::Output::SVG, code)?;
        Ok::<_, Error>(vm.manifest(&bytes)["verification"].clone())
    };
    let a = run(src).unwrap();
    let b = run(&clipped).unwrap();
    assert!(a["baseline"]["wav"].is_string());
    assert_eq!(a["baseline"]["wav"], b["baseline"]["wav"]);
    let claim = " verify!{mix.preClipPeak≤1;}";
    run(&format!("{src}{claim}")).unwrap();
    let e = run(&format!("{clipped}{claim}")).unwrap_err();
    assert_eq!(e.code, "E_VERIFY");
    let peak = &e.details["verification"]["witness"]["mix"];
    assert_eq!(peak["peak"], 1.5);
    assert_eq!(peak["events"][0]["track"], 2);
}

#[test]
fn affine_paths_respect_open_domains_and_replay_rational_models() {
    let joint = "vela! 0.8; params!(x:ℝ[0,1]=1,y:ℝ[0,1]=.5) where{0<y<x;}
      function positive(t){if(t>0){return t;} return -t;}
      svg!{} verify! ideal{x-y>0; positive(y-x)=x-y; ∀ t ∈ (0,x), 0<t<x;}";
    let r = check(joint, &[]).unwrap();
    assert!(r["claims"][0]["affine_paths"].as_u64().unwrap() > 0);
    // The endpoints, default, and midpoint all pass.
    let hidden="vela! 0.8; params!(x:ℝ[0,1]=1) function f(t){return t<.75?2*t:0;} svg!{} verify! ideal{f(x)≤1;}";
    for name in ["x", "exact"] {
        let e = fails(&hidden.replace('x', name), "E_VERIFY");
        assert_eq!(e.details["verification"]["witness"]["exact"][name], "5/8");
    }
    let mut vm = Execution::new(Options {
        check: true,
        verification_steps: 1,
        ..Default::default()
    });
    let e = vm.compile(vela_core::Output::SVG, joint).unwrap_err();
    assert_eq!(e.code, "E_VERIFY_UNKNOWN");
}

#[test]
fn invalid_expressions_cannot_prove_an_identity() {
    for (expr, why) in [
        ("1/(t-.25)", "division by zero"),
        ("Math.sqrt(t-.25)", "negative square root"),
        ("[1,2][2]", "index outside vector"),
    ] {
        let code=format!("vela! 0.8; params!(x:ℝ[0,1]=1) function f(t){{return {expr};}} svg!{{}} verify! ideal{{f(x)=f(x);}}");
        let e = fails(&code, "E_VERIFY");
        assert_eq!(
            e.details["verification"]["witness"]["comparison"]["undefined"],
            why
        );
    }
    let index="vela! 0.8;const a=[1,2];function f(i){return a[i];} svg!{} verify! ideal{∀ i:Fin(3),f(i)>0;}";
    let e = fails(index, "E_VERIFY");
    assert_eq!(e.details["verification"]["witness"]["i"], 2);
}

#[test]
fn induction_checks_both_margins_and_the_recursive_call() {
    let code = include_str!("../../../examples/verification/branches.vela");
    let r = check(code, &[]).unwrap();
    assert_eq!(r["claims"][0]["method"], "natural_induction");
    assert_eq!(r["claims"][0]["induction"]["step_margin_lower"], "0");
    fails(&code.replace("reach(n-1)", "reach(n)"), "E_VERIFY_UNKNOWN");
    fails(&code.replace("L+q*reach", "2*L+q*reach"), "E_VERIFY");
}

#[test]
fn screen_tolerance_and_smooth_motion_are_continuous() {
    let scale = r##"vela! 0.8;svg! "-10 -10 20 20" width="40" height="60" {circle! 5 0 1 id="a";} verify! artifact{centerError("a",0,4,0)≤px(1);}"##;
    fails(scale, "E_VERIFY");
    check(&scale.replace("px(1)", "px(2)"), &[]).unwrap();
    let src = r###"vela! 0.8;function p(t:ℝ):ℝ²{return [t,4*t*(1-t)];}
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10" width="10" height="10">
    <circle cx="0" cy="0" r="1" id="a">
    <animate attributeName="cx" dur="1s" repeatCount="indefinite" values="0;1"/>
    </circle>
    </svg>
verify! artifact{trajectoryError("a",p)≤px(.1);}"###;
    let e = fails(src, "E_VERIFY");
    assert_eq!(
        e.details["verification"]["witness"]["comparison"]["time"],
        "1/2"
    );
    fails(&src.replace("4*t*(1-t)", "0/(t-.5)"), "E_VERIFY_UNKNOWN");
    check(&src.replace("4*t*(1-t)", "0"), &[]).unwrap();
}

#[test]
fn exact_export_never_infers_a_curve_from_sampled_poses() {
    let code = "vela! 0.9; duration! 1s; svg! { circle! $(100*time) $(100*time**2) 2; }";
    check(code, &[]).unwrap();
    let mut vm = Execution::new(Options::default());
    let svg = vm.compile(vela_core::Output::SVG, code).unwrap();
    let text = std::str::from_utf8(&svg).unwrap();
    assert!(text.contains("attributeName=\"cx\""));
    assert!(text.contains("attributeName=\"cy\""));
    assert!(text.contains(";25;"));
    assert!(
        vm.manifest(&svg)["svg_optimization"]["sampled_intervals"]
            .as_u64()
            .unwrap()
            > 1
    );
    // A curve without a delivery interval still cannot be sampled.
    let e = Execution::new(Options::default())
        .compile(vela_core::Output::SVG, &code.replace("duration! 1s;", ""))
        .unwrap_err();
    assert_eq!(e.code, "E_EXPORT_UNSUPPORTED");
    assert!(e.message.contains("--start"));
}

#[test]
fn instrument_bound_uses_enclosures_and_detects_an_excessive_partial() {
    let lib = include_str!("../../../examples/verification/lib/timbre.vela");
    let report = check(lib, &[]).unwrap();
    assert_eq!(
        report["claims"][0]["evidence"]["coverage"],
        "parameter_family"
    );
    let test = lib.replace("∀ a ∈ [0,1760*π], b ∈ [0,.4], ‖reed(a,b)‖", "‖reed(π/2,0)‖");
    check(&test, &[]).unwrap();
    fails(&test.replace(".6*Math.sin", "1.2*Math.sin"), "E_VERIFY");
}

#[test]
fn captured_arrays_must_be_stable_across_the_parameter_family() {
    let src = "vela! 0.8; params!(k:ℕ[0,1]=0) const a=[1,2]; \
               function f(){return a[0];} svg!{} verify! ideal { f()=1; }";
    check(src, &[]).unwrap();
    check(&src.replace("svg!{}", "const b=[]; b.push(9); svg!{}"), &[]).unwrap();
    for mutation in [
        "a[0]=9;",
        "const b=a; b[0]++;",
        "const b=[]; function edit(b){b[0]=9;} edit(a);",
        "const b=[]; const edit=b=>b.reverse(); edit(a);",
        "if(k>0){a.fill(9);}",
        "function edit(b){b[0]=9;} edit(a);",
        "const m='reverse'; a[m]();",
    ] {
        let err = fails(
            &src.replace("svg!{}", &format!("{mutation}svg!{{}}")),
            "E_VERIFY_UNKNOWN",
        );
        assert!(err.message.contains("writes to array a"), "{}", err.message);
    }
    // The algebra fallback must not certify an orbit from an old initializer.
    let orbit =
        "vela! 0.8;const a=[Math.cos(0),Math.sin(0)]; a[0]=9; svg!{} verify! ideal {‖a‖=1;}";
    fails(orbit, "E_VERIFY_UNKNOWN");
}

#[test]
fn trajectory_cannot_reuse_a_mutated_array_initializer() {
    let src = r###"vela! 0.8;
const a=[1,2]; const alias=a; alias[0]=9;
function f(t){return a;}
const actualX=f(0)[0];
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="100" height="100">
    <circle cx="1" cy="2" r="1" id="dot">
    <animate attributeName="cx" dur="1s" repeatCount="indefinite" values="1;1"/>
    </circle>
    </svg>
verify! {actualX=9;}
verify! artifact {trajectoryError("dot",f)≤px(.1);}"###;
    for optimization in [0, 2] {
        let mut vm = Execution::new(Options {
            check: true,
            optimization,
            ..Default::default()
        });
        let e = verify_fixture(&mut vm, src).unwrap_err();
        assert_eq!(e.code, "E_VERIFY_UNKNOWN");
        assert!(e.message.contains("writes to array a"), "{}", e.message);
    }
    let stable = src.replace("const alias=a; alias[0]=9;", "");
    check(&stable.replace("actualX=9", "actualX=1"), &[]).unwrap();
    fails(&stable.replace("[1,2]", "[9,2]"), "E_VERIFY");
}

#[test]
fn strict_array_identity_is_not_vector_equality() {
    let src = "vela! 0.8; function bad(n:ℕ[0,1]):ℝ[0,1] {return [n] === [n] ? 0 : 99;} \
               svg!{} verify! ideal {1=1;}";
    for op in ["===", "!=="] {
        let e = fails(&src.replace("===", op), "E_VERIFY_UNKNOWN");
        assert!(e.message.contains("reference identity"), "{}", e.message);
    }
    fails(&src.replace("svg!{}", "const v=bad(0); svg!{}"), "E_DOMAIN");
    check(
        "vela! 0.8; function v(n){return [n,n];} function f(n){return n===0 ? 1:0;}
           svg!{} verify! ideal {v(1)=v(1); v(1)≠v(2); f(0)=1;}",
        &[],
    )
    .unwrap();
}

#[test]
fn bounded_component_obligations_survive_proof_limits() {
    let src = "vela! 0.8; function bad(n:ℕ[0,4097]):ℝ[0,1]{return 2;} svg!{} verify! ideal{1=1;}";
    let e = fails(src, "E_VERIFY_UNKNOWN");
    assert!(e.message.contains("enumeration budget"));
    fails(&src.replace("4097", "4096"), "E_VERIFY");
    fails(&src.replace("4097]", "1]=0"), "E_VERIFY");
    let params = (0..17)
        .map(|i| format!("x{i}:ℝ[0,1]"))
        .collect::<Vec<_>>()
        .join(",");
    fails(&src.replace("n:ℕ[0,4097]", &params), "E_VERIFY_UNKNOWN");
    let mut vm = Execution::new(Options::default());
    let svg = vm.compile(vela_core::Output::SVG, src).unwrap();
    let report = vm.manifest(&svg);
    let claim = &report["verification"]["claims"][1];
    assert_eq!(claim["status"], "unknown");
    assert!(claim["claim"]
        .as_str()
        .unwrap()
        .contains("bad(n: ℕ[0,4097])"));
    assert!(vm
        .trace
        .warnings
        .iter()
        .any(|w| w.code == "W_VERIFY_UNKNOWN"));
}

#[test]
fn local_points_follow_serialized_transforms_and_repeat_boundaries() {
    let src = r###"vela! 0.8;
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
    <g transform="translate(10 20) scale(2 3)">
    <g id="link" transform="translate(99 99)">
    <animateTransform attributeName="transform" type="translate" values="0 0;4 6;8 0" keyTimes="0;0.25;1" dur="2s" repeatCount="indefinite"/>
    <animateTransform attributeName="transform" type="rotate" from="0 1 1" to="360 1 1" dur="2000ms" additive="sum" repeatCount="indefinite"/>
    </g>
    </g>
    </svg>
verify! artifact {
  svg.point("link",0,2,1)=vector(14,23);
  svg.point("link",.5,2,1)=vector(20,44);
  svg.point("link",2,2,1)=vector(14,23);
  svg.point("link",1.25,1,1)=vector(24,32);
}"###;
    check(src, &[]).unwrap();
    let delayed = fails(
        &src.replace("repeatCount=", r##"begin="1s" repeatCount="##),
        "E_VERIFY",
    );
    assert_eq!(
        delayed.details["verification"]["witness"]["comparison"]["left"],
        json!([212, 320])
    );
    for replacement in [
        r##"calcMode="discrete""##,
        r##"begin="click""##,
        r##"accumulate="sum""##,
    ] {
        fails(
            &src.replace(r##"dur="2s""##, &format!(r##"dur="2s" {replacement}"##)),
            "E_VERIFY_UNKNOWN",
        );
    }
    fails(
        &src.replace(r##"id="link""##, r##"id="link" style="transform: none""##),
        "E_VERIFY_UNKNOWN",
    );
    fails(
        &src.replace(r##"id="link""##, r##"id="link" transform-origin="center""##),
        "E_VERIFY_UNKNOWN",
    );
    fails(
        &src.replace(r##"id="link""##, r##"id="missing""##),
        "E_VERIFY_UNKNOWN",
    );
}

#[test]
fn continuous_anchor_distance_cancels_only_synchronous_isometries() {
    let src = r###"vela! 0.8;
<svg xmlns="http://www.w3.org/2000/svg">
    <g id="arm">
    <animateTransform attributeName="transform" type="rotate" from="0" to="360" dur="1s" repeatCount="indefinite"/>
    <g id="foot" transform="translate(-697 -878)"/>
    <g id="pedal"/>
    </g>
    </svg>
verify! artifact {
  ∀ t ∈ [0,1], ‖svg.point("foot",t,697,873)-svg.point("pedal",t,0,-5)‖ ≤ .5;
}"###;
    check(src, &[]).unwrap();
    let drift = fails(&src.replace("-878", "-898"), "E_VERIFY");
    assert_eq!(drift.details["verification"]["witness"]["t"], "0.5");
    fails(&src.replace("\"pedal\",t", "\"pedal\",0"), "E_VERIFY");
    fails(
        &src.replace(r##"g id="arm""##, r##"g id="arm" transform="scale(2)""##)
            .replace(r##"from="0""##, r##"additive="sum" from="0""##)
            .replace("-878", "-878.4"),
        "E_VERIFY",
    );
}

#[test]
fn anchors_find_an_interior_violation_and_check_the_full_time_domain() {
    let src = r###"vela! 0.8;
<svg xmlns="http://www.w3.org/2000/svg">
    <g id="hub"/>
    <g id="pedal">
    <animateTransform attributeName="transform" type="translate" from="5 0" to="0 5" dur="1s" repeatCount="indefinite"/>
    </g>
    </svg>
verify! artifact {
  ∀ t ∈ [0,1], 4 ≤ ‖svg.point("pedal",t)-svg.point("hub",t)‖ ≤ 6;
}"###;
    let err = fails(src, "E_VERIFY");
    assert_eq!(err.details["verification"]["witness"]["t"], "0.5");
    check(&src.replace("4 ≤", "3 ≤"), &[]).unwrap();
    let reset = src.replace(
        "[0,1], 4 ≤ ‖svg.point(\"pedal\",t)-svg.point(\"hub\",t)‖ ≤ 6",
        "[.5,1], svg.point(\"pedal\",t)[1]>0",
    );
    assert_eq!(
        fails(&reset, "E_VERIFY").details["verification"]["witness"]["t"],
        1
    );
    let unsupported = src.replace(
        r##"<g id="hub"/>"##,
        r##"<g id="hub"><animateMotion path="M0 0H1" dur="1s"/></g>"##,
    );
    fails(&unsupported, "E_VERIFY_UNKNOWN");
    fails(
        &src.replace("4 ≤", "3 ≤").replace("0,1]", "-1,1]"),
        "E_VERIFY_UNKNOWN",
    );
}

#[test]
fn nonuniform_motion_is_certified_on_explicit_keys() {
    let src = r#"vela! 0.9;
    duration! 1s;
    const x=keyframes(time, [[0,0],[.25,25],[1,25]]);
    svg! "0 0 100 100" width=100 height=100 {circle! $x 0 2 id=dot;}
    verify! artifact {centerError("dot",.125,12.5,0)≤px(0); centerError("dot",.8,25,0)≤px(0);}"#;
    let mut vm = Execution::new(Options {
        check: true,
        optimization: 2,
        ..Default::default()
    });
    let svg = vm.compile(vela_core::Output::SVG, src).unwrap();
    assert!(std::str::from_utf8(&svg)
        .unwrap()
        .contains(r#"keyTimes="0;0.25;1""#));
    fails(&src.replace("12.5,0", "12.6,0"), "E_VERIFY");
}

#[test]
fn independent_tracks_compare_unwrapped_angles_and_all_pivot_coordinates() {
    let src = r###"vela! 0.8;
<svg xmlns="http://www.w3.org/2000/svg">
    <g id="a">
    <animateTransform attributeName="transform" type="rotate" from="30 5 6" to="390 5 6" dur="1.25s" repeatCount="indefinite"/>
    </g>
    <g id="b">
    <animateTransform attributeName="transform" type="rotate" values="390 5 6;570 5 6;750 5 6" keyTimes="0;.5;1" dur="1250ms" repeatCount="indefinite"/>
    </g>
    </svg>
verify! artifact { ∀ t ∈ [0,10], ‖svg.point("a",t,52,0)-svg.point("b",t,52,0)‖ ≤ 0; }"###;
    let r = check(src, &[]).unwrap();
    assert!(r["claims"][0]["evidence"]["steps"].as_u64().unwrap() < 500);
    for (old, new) in [
        ("570 5 6;750", "750 5 6;1110"), // same endpoints modulo 360, one extra turn
        ("570 5 6", "571 5 6"),
        ("570 5 6", "570 5 7"),
        ("1250ms", "1200ms"),
        ("0;.5;1", "0;.4;1"),
    ] {
        let e = fails(&src.replace(old, new), "E_VERIFY");
        assert!(!e.details["verification"]["witness"]["t"].is_null());
    }
}

#[test]
fn relative_motion_cancels_distinct_factorizations_over_the_entire_period() {
    // Three non-collinear points determine the full affine transform.
    let src = r###"vela! 0.8;
<svg xmlns="http://www.w3.org/2000/svg">
    <g id="a">
    <animateTransform attributeName="transform" type="rotate" from="30 52 -4" to="390 52 -4" dur="1.25s" repeatCount="indefinite"/>
    </g>
    <g transform="translate(52 -4)">
    <g>
    <animateTransform attributeName="transform" type="rotate" from="15" to="195" dur="1.25s" repeatCount="indefinite"/>
    <g>
    <animateTransform attributeName="transform" type="rotate" from="15" to="195" dur="1.25s" repeatCount="indefinite"/>
    <g id="b" transform="translate(-52 4)"/>
    </g>
    </g>
    </g>
    </svg>
verify! artifact {
  ∀ t ∈ [0,10], ‖svg.point("a",t)-svg.point("b",t)‖ ≤ 0;
  ∀ t ∈ [0,10], ‖svg.point("a",t,1,0)-svg.point("b",t,1,0)‖ ≤ 0;
  ∀ t ∈ [0,10], ‖svg.point("a",t,0,1)-svg.point("b",t,0,1)‖ ≤ 0;
}"###;
    check(src, &[]).unwrap();
    fails(&src.replace("-52 4", "-52 4.1"), "E_VERIFY");
    let pedal = r###"vela! 0.8;
<svg xmlns="http://www.w3.org/2000/svg">
    <g>
    <animateTransform attributeName="transform" type="rotate" from="30" to="390" dur="1.25s" repeatCount="indefinite"/>
    <g transform="translate(52 0)">
    <g id="a">
    <animateTransform attributeName="transform" type="rotate" from="-30" to="-390" dur="1.25s" repeatCount="indefinite"/>
    </g>
    </g>
    </g>
    <g transform="translate(0 -4)">
    <g id="b">
    <animateTransform attributeName="transform" type="rotate" from="30" to="390" dur="1.25s" repeatCount="indefinite"/>
    </g>
    </g>
    </svg>
verify! artifact { ∀ t ∈ [0,10], ‖svg.point("a",t,0,-4)-svg.point("b",t,52,0)‖ ≤ 0; }"###;
    check(pedal, &[]).unwrap();
    // A remaining rotating vector has constant length.
    check(&pedal.replace("t,52,0)‖ ≤ 0", "t,51,0)‖ = 1"), &[]).unwrap();
    fails(&pedal.replace("t,52,0", "t,51,0"), "E_VERIFY");
}

#[test]
fn piecewise_relative_motion_observes_knots_different_clocks_and_resets() {
    let src = r###"vela! 0.8;
<svg xmlns="http://www.w3.org/2000/svg">
    <g id="a">
    <animateTransform attributeName="transform" type="translate" values="0 0;4 0;0 0" keyTimes="0;.25;1" dur="1s" repeatCount="indefinite"/>
    </g>
    <g id="b">
    <animateTransform attributeName="transform" type="translate" values="0 0;4 0;0 0;4 0;0 0" keyTimes="0;.125;.5;.625;1" dur="2s" repeatCount="indefinite"/>
    </g>
    </svg>
verify! artifact { ∀ t ∈ [.125,4], ‖svg.point("a",t)-svg.point("b",t)‖ ≤ 0; }"###;
    check(src, &[]).unwrap();
    fails(&src.replace(".625", ".65"), "E_VERIFY");
    let reset = r###"vela! 0.8;
<svg xmlns="http://www.w3.org/2000/svg">
    <g id="a">
    <animateTransform attributeName="transform" type="translate" from="0 0" to="10 0" dur="1s" repeatCount="indefinite"/>
    </g>
    <g id="b">
    <animateTransform attributeName="transform" type="translate" from="0 0" to="20 0" dur="2s" repeatCount="indefinite"/>
    </g>
    </svg>
verify! artifact { ∀ t ∈ [0,1], ‖svg.point("a",t)-svg.point("b",t)‖ ≤ 0; }"###;
    let err = fails(reset, "E_VERIFY");
    assert_eq!(err.details["verification"]["witness"]["t"], 1);
    check(&reset.replace("[0,1]", "[0,.999]"), &[]).unwrap();
}

#[test]
fn rotating_bounds_split_at_wrap_and_unknown_preserves_the_inconclusive_box() {
    let src = r###"vela! 0.8;
<svg xmlns="http://www.w3.org/2000/svg">
    <g id="spin">
    <animateTransform attributeName="transform" type="rotate" from="0" to="360" dur="1s" repeatCount="indefinite"/>
    </g>
    </svg>
verify! artifact { ∀ t ∈ [.999,1], svg.point("spin",t,1,0)[0] > .99; }"###;
    check(src, &[]).unwrap();
    fails(&src.replace(r##"to="360""##, r##"to="180""##), "E_VERIFY");
    let uncertain = src.replace(
        r#"[.999,1], svg.point("spin",t,1,0)[0] > .99"#,
        r#"[0,1], ‖svg.point("spin",t,1,0)‖ ≤ 1"#,
    );
    let error = fails(&uncertain, "E_VERIFY_UNKNOWN");
    let report = &error.details["verification"];
    let d = &report["diagnostic"];
    assert_eq!(d["kind"], "subdivision_depth");
    assert_eq!(d["objects"], json!(["spin"]));
    assert_eq!(d["interval"]["hi"], "1/65536");
    assert_eq!(d["depth"], d["max_depth"]);
    assert_eq!(d["comparison"]["right"]["lo"], "1");
    assert_eq!(d["steps"]["claim"], report["evidence"]["steps"]);
    assert!(d["steps"]["limit"].is_null());
    assert!(d["motion_steps"]["bounds"].as_u64().unwrap() > 0);
    assert!(report.get("witness").is_none());
    assert!(error.message.contains("bounds ["));
    // A limit reached during the final probe must not masquerade as a depth limit.
    let limit = d["steps"]["pass"].as_u64().unwrap() as usize - 1;
    let mut vm = Execution::new(Options {
        check: true,
        verification_steps: limit,
        ..Default::default()
    });
    let e = verify_fixture(&mut vm, &uncertain).unwrap_err();
    let d = &e.details["verification"]["diagnostic"];
    assert_eq!(d["kind"], "step_limit");
    assert_eq!(d["steps"]["limit"], limit);
    assert_eq!(d["comparison"]["right"]["lo"], "1");
}

#[test]
fn moving_pivots_use_translation_in_the_correct_rotated_basis() {
    let src = r###"vela! 0.8;
<svg xmlns="http://www.w3.org/2000/svg">
    <g id="a">
    <animateTransform attributeName="transform" type="rotate" values="20 5 6;-80 7 4;350 2 3" dur="1s" repeatCount="indefinite"/>
    </g>
    <g>
    <animateTransform attributeName="transform" type="translate" values="5 6;7 4;2 3" dur="1s" repeatCount="indefinite"/>
    <g>
    <animateTransform attributeName="transform" type="rotate" values="110;10;440" dur="1s" repeatCount="indefinite"/>
    <g transform="rotate(-90)">
    <g id="b">
    <animateTransform attributeName="transform" type="translate" values="-5 -6;-7 -4;-2 -3" dur="1s" repeatCount="indefinite"/>
    </g>
    </g>
    </g>
    </g>
    </svg>
verify! artifact { ∀ t ∈ [0,2], ‖svg.point("a",t,34,16)-svg.point("b",t,34,16)‖ ≤ 0; }"###;
    check(src, &[]).unwrap();
    fails(&src.replace("-7 -4", "-7 -3"), "E_VERIFY");
}

#[test]
fn step_limits_round_trip_and_input_checks_respect_explicit_limits() {
    let opts = Options::default();
    let encoded = serde_json::to_value(&opts).unwrap();
    assert_eq!(encoded["limits"]["steps"], json!(null));
    assert_eq!(encoded["verification_steps"], json!(null));
    let decoded: Options = serde_json::from_value(encoded).unwrap();
    assert_eq!(decoded.limits.steps, usize::MAX);
    assert_eq!(decoded.verification_steps, usize::MAX);
    let mut vm = Execution::new(Options {
        verification_steps: 1,
        ..Default::default()
    });
    let err = vm
        .compile(
            vela_core::Output::SVG,
            "vela! 0.8; params!(x:ℝ[0,1]=1) where{x>0;} svg!{}",
        )
        .unwrap_err();
    let report = &err.details["verification"];
    assert_eq!(err.code, "E_VERIFY_UNKNOWN");
    assert_eq!(report["scope"], "input");
    assert_eq!(report["diagnostic"]["kind"], "step_limit");
}

#[test]
fn object_states_decode_nested_clocks_and_whole_turns() {
    let src = r###"vela! 0.8;
    const T=4;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
    <g>
    <animateTransform attributeName="transform" type="rotate" from="28" to="388" dur="4s" repeatCount="indefinite"/>
    <g id="fish">
    <path d="M1 0 L2 0">
    <animate attributeName="d" values="M1 0 L2 0;M1 0 L3 1;M1 0 L2 0" dur="2s" repeatCount="indefinite"/>
    </path>
    <circle cx="3" cy="4" r="1"/>
    </g>
    </g>
    </svg>
    verify! artifact { @fish(0) ≈ @fish(T⁻); @fish(0) = @fish(T⁻); @svg(0) = @svg(T⁻); }"###;
    check(src, &[]).unwrap();
    check(&format_fixture(src, true), &[]).unwrap();
    let err = fails(&src.replace("@fish(T⁻)", "@fish(2⁻)"), "E_VERIFY");
    let c = &err.details["verification"]["witness"]["comparison"];
    assert_eq!(c["object"], "fish");
    assert_eq!(c["times"], json!(["0", "2⁻"]));
    assert_eq!(c["unit"], "user units");
}

#[test]
fn state_displacement_proves_curves_and_finds_interior_witnesses() {
    let src = r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="200" height="200">
    <g id="a" transform="scale(2)">
    <path d="M0 0 Q5 0 10 0">
    <animate attributeName="d" values="M0 0 Q5 0 10 0;M0 0 Q5 .075 10 0" dur="1s" repeatCount="indefinite"/>
    </path>
    </g>
    </svg>
    verify! artifact {
      @a(0) ≈ @a(1⁻);
      ‖@a(0)-@a(1⁻)‖ ≤ px(.15);
      ‖@a(0)-@a(1⁻)‖ ≤ .075;
      @a(0) = @a(1);
    }"###;
    check(src, &[]).unwrap();
    let error = fails(&src.replace("5 .075", "5 .08"), "E_VERIFY");
    let c = &error.details["verification"]["witness"]["comparison"];
    assert_eq!(c["segment"], 2);
    assert_eq!(c["difference"], "0.16");
    assert_eq!(c["unit"], "CSS px");
    fails(&src.replace("≈", "="), "E_VERIFY");
    fails(
        &src.replace(r##" width="200" height="200""##, ""),
        "E_VERIFY_UNKNOWN",
    );
}

#[test]
fn state_appearance_respects_alpha_and_geometry_is_separate() {
    let src = r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
    <g id="a">
    <circle cx="0" cy="0" r="5">
    <animate attributeName="fill" values="red;#fe0000" dur="1s" repeatCount="indefinite"/>
    </circle>
    <g opacity="0">
    <circle cx="4" cy="4" r="2">
    <animate attributeName="cx" values="4;40" dur="1s" repeatCount="indefinite"/>
    </circle>
    </g>
    </g>
    </svg>
    verify! artifact { @a(0) ≈ @a(1⁻); }"###;
    check(src, &[]).unwrap();
    check(&src.replace("#fe0000", "#ff0000").replace('≈', "="), &[]).unwrap();
    fails(&src.replace("#fe0000", "blue"), "E_VERIFY");
    fails(
        &src.replace(r##"opacity="0""##, r##"opacity="1""##),
        "E_VERIFY",
    );
    fails(
        &src.replace(
            r##"attributeName="fill" values="red;#fe0000""##,
            r##"attributeName="opacity" values="1;.95""##,
        ),
        "E_VERIFY",
    );
    let geometry = src.replace("@a(0) ≈ @a(1⁻)", "‖@a(0)-@a(1⁻)‖ ≤ 0");
    check(
        &geometry.replace("#fe0000", "blue").replace("4;40", "4;4"),
        &[],
    )
    .unwrap();
    fails(&geometry, "E_VERIFY");
}

#[test]
fn state_checks_follow_use_and_clipping_references() {
    let src = r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20">
    <defs>
    <clipPath id="window">
    <rect x="0" y="0" width="10" height="10">
    <animate attributeName="width" values="10;11;10" dur="1s" repeatCount="indefinite"/>
    </rect>
    </clipPath>
    <g id="shape">
    <circle cx="1" cy="2" r="3">
    <animate attributeName="r" values="3;4;3" dur="1s" repeatCount="indefinite"/>
    </circle>
    </g>
    </defs>
    <g id="art" clip-path="url(#window)">
    <use href="#shape"/>
    </g>
    </svg>
    verify! artifact {@art(0) ≈ @art(1⁻);}"###;
    check(src, &[]).unwrap();
    fails(&src.replace("11;10", "11;12"), "E_VERIFY");
    fails(&src.replace("4;3", "4;5"), "E_VERIFY");
}

#[test]
fn state_interpolation_begins_and_resets_on_the_correct_side() {
    let src = r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
    <circle cx="0" cy="0" r="4" id="dot">
    <animate attributeName="cx" values="1;5;9" keyTimes="0;.25;1" begin="1s" dur="2s"/>
    </circle>
    </svg>
    verify! artifact {
        @dot(0) = @dot(1⁻);
        @dot(0) = @dot(3);
        ‖@dot(1)-@dot(1.5)‖ ≤ 4;
        ‖@dot(0)-@dot(3⁻)‖ ≤ 9;
    }"###;
    check(src, &[]).unwrap();
    fails(&src.replace("≤ 4", "≤ 3.99"), "E_VERIFY");
    fails(&src.replace("≤ 9", "≤ 8.99"), "E_VERIFY");
}

#[test]
fn state_unsupported_effects_do_not_prove_by_sampling() {
    let src = r##"vela! 0.8;
    svg! "0 0 20 20" {
      defs! {filter! id=blur {feGaussianBlur! stdDeviation=2;}}
      circle! 0 0 2 id=a filter="url(#blur)";
    }
    verify! artifact {@a(0) ≈ @a(1⁻);}"##;
    fails(src, "E_VERIFY_UNKNOWN");
}

#[test]
fn state_bounds_follow_geometry_under_the_viewport_and_report_units() {
    let src = r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="300" height="200">
    <g id="art">
    <ellipse cx="2" cy="3" rx="4" ry="1">
    <animate attributeName="rx" values="4;4.075" dur="1s" repeatCount="indefinite"/>
    </ellipse>
    <line x1="0" y1="0" x2="1" y2="1" stroke="red">
    <animate attributeName="stroke-width" values="1;1.075" dur="1s" repeatCount="indefinite"/>
    </line>
    <polygon points="0,0 1,2 3,4">
    <animate attributeName="points" values="0,0 1,2 3,4;0,0 1,2 3.075,4" dur="1s" repeatCount="indefinite"/>
    </polygon>
    </g>
    </svg>
    verify! artifact {@art(0) ≈ @art(1⁻);}"###;
    let r = check(src, &[]).unwrap();
    assert_eq!(r["claims"][0]["state_checks"][0]["unit"], "CSS px");
    for value in ["3.075", "4.075", "1.075"] {
        fails(&src.replace(value, "9"), "E_VERIFY");
    }
}

#[test]
fn one_sided_velocity_distinguishes_a_reversal_and_a_reset() {
    let src = r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="200" height="200">
    <circle cx="0" cy="0" r="2" id="piston">
    <animate attributeName="cx" values="0;100;0" dur="2s" repeatCount="indefinite"/>
    </circle>
    </svg>
    verify! artifact {
        @piston(0) = @piston(2⁻);
        @piston′(1⁻).center = [100,0];
        @piston′(1).x = -100;
        @piston′(0) = @piston′(2);
        ‖@piston′(0)-@piston′(2⁻)‖ ≤ 200;
        ‖@piston′(0).center-@piston′(2⁻).center‖ ≤ px(400);
        ∀ t ∈ [0,2], ‖@piston′.center‖ ≤ 100;
    }"###;
    for compact in [false, true] {
        check(&format_fixture(src, compact), &[]).unwrap();
    }
    let e = fails(&src.replace("≤ 200", "≤ px(399.99)"), "E_VERIFY");
    let c = &e.details["verification"]["witness"]["comparison"];
    assert_eq!(c["unit"], "CSS px/s");
    assert_eq!(c["difference"], "400");
    fails(&src.replace("px(400)", "px(399.9)"), "E_VERIFY");
    fails(&src.replace("≤ 100", "≤ 99"), "E_VERIFY");
    fails(
        &src.replace("@piston′(0) =", "@piston′(0) ≈"),
        "E_VERIFY_UNKNOWN",
    );
    fails(
        &src.replace("@piston′(0) =", "@piston(0) ="),
        "E_VERIFY_UNKNOWN",
    );
}

#[test]
fn velocity_uses_key_times_seconds_and_independent_clocks() {
    let src = r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="100" height="100">
    <circle cx="0" cy="0" r="1" id="a">
    <animate attributeName="cx" values="0;30;0" keyTimes="0;.25;1" dur="2000ms" repeatCount="indefinite"/>
    </circle>
    </svg>
    verify! artifact {
        @a′(.5⁻).x=60; @a′(.5).x=-20;
        ‖@a′(.5⁻)-@a′(.5)‖ ≤ 80;
        ∀ t ∈ [0,2), ‖@a′.center‖ ≤ 60;
    }"###;
    check(src, &[]).unwrap();
    fails(&src.replace("≤ 80", "≤ 79.9"), "E_VERIFY");
    fails(&src.replace("≤ 60", "≤ 59.9"), "E_VERIFY");
    let timed = r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
    <g id="pin">
    <animateTransform attributeName="transform" type="translate" values="0 0;2 0;0 0" dur="1s" repeatCount="indefinite"/>
    <circle cx="0" cy="0" r="2">
    <animate attributeName="cx" values="0;10" begin="1s" dur="1s" fill="freeze"/>
    </circle>
    </g>
    </svg>
    verify! artifact {
        ‖@pin′(0)-@pin′(2⁻)‖ ≤ 2;
        ‖@pin′(1)-@pin′(1⁻)‖ ≤ 18;
        @pin′(2) = @pin′(0);
    }"###;
    check(timed, &[]).unwrap();
    fails(&timed.replace("≤ 2", "≤ 1.99"), "E_VERIFY");
    fails(&timed.replace("≤ 18", "≤ 17.99"), "E_VERIFY");
}

#[test]
fn velocity_differentiates_rotating_frames_and_moving_pivots() {
    let src = r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
    <g id="arm">
    <animateTransform attributeName="transform" type="rotate" from="0" to="360" dur="2s" repeatCount="indefinite"/>
    <path d="M0 0 L10 0"/>
    </g>
    <g id="pin">
    <animateTransform attributeName="transform" type="rotate" values="180 0 0;180 1 0;180 0 0" dur="2s" repeatCount="indefinite"/>
    <circle cx="0" cy="0" r="1"/>
    </g>
    </svg>
    verify! artifact {
        @arm′(0) = @arm′(2⁻);
        ‖@arm′(0)-@arm′(1)‖ ≤ 62.84;
        ‖@pin′(0)-@pin′(2⁻)‖ ≤ 4;
    }"###;
    check(src, &[]).unwrap();
    fails(&src.replace("62.84", "62.83"), "E_VERIFY");
    fails(&src.replace("≤ 4", "≤ 3.99"), "E_VERIFY");
}

#[test]
fn velocity_differentiates_scale_times_deformation_and_shared_rotation() {
    let src = r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 50 50">
    <g id="arm">
    <animateTransform attributeName="transform" type="scale" values="1;2" dur="1s" repeatCount="indefinite"/>
    <path d="M0 0 L1 0">
    <animate attributeName="d" values="M0 0 L1 0;M0 0 L4 0" dur="1s" repeatCount="indefinite"/>
    </path>
    </g>
    <g id="wheel">
    <animateTransform attributeName="transform" type="rotate" values="0;360" dur="1s" repeatCount="indefinite"/>
    <path d="M0 0 L1 0">
    <animate attributeName="d" values="M0 0 L1 0;M0 0 L2 0" dur="1s" repeatCount="indefinite"/>
    </path>
    </g>
    </svg>
    verify! artifact {
        ‖@arm′(0)-@arm′(1⁻)‖ ≤ 6;
        ‖@wheel′(0)-@wheel′(1⁻)‖ ≤ 6.29;
    }"###;
    check(src, &[]).unwrap();
    fails(&src.replace("≤ 6;", "≤ 5.99;"), "E_VERIFY");
    fails(&src.replace("6.29", "6.28"), "E_VERIFY");
}

#[test]
fn velocity_checks_bezier_interiors_and_local_instances() {
    let src = r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 50 50">
    <defs>
    <path d="M0 0 Q1 0 2 0" id="fin">
    <animate attributeName="d" values="M0 0 Q1 0 2 0;M0 0 Q1 4 2 0;M0 0 Q1 0 2 0" dur="2s" repeatCount="indefinite"/>
    </path>
    </defs>
    <use id="fish" href="#fin" transform="scale(2)"/>
    </svg>
    verify! artifact {
        @fish(0) = @fish(2⁻);
        ‖@fish′(0)-@fish′(2⁻)‖ ≤ 8;
    }"###;
    check(src, &[]).unwrap();
    fails(&src.replace("≤ 8", "≤ 7.99"), "E_VERIFY");
}

fn artifact_case(claim: &str) -> String {
    format!(
        r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="200" height="200">
    <circle cx="20" cy="50" r="2" id="a">
    <animate attributeName="cx" values="20;60" dur="2s" repeatCount="indefinite"/>
    </circle>
    <circle cx="50" cy="50" r="3" id="b"/>
    </svg>
    verify! artifact {{ {claim}; }}"###
    )
}

#[test]
fn pixel_bounds_survive_reordering_and_chains() {
    for claim in [
        "‖[20.4,50]-@a(0).center‖ ≤ px(.5)",
        "px(.5) ≥ ‖@a(0).center-[20.4,50]‖",
        "0 ≤ ‖@a(0).center-[20.4,50]‖ ≤ px(.5)",
        "px(.5) ≥ ‖[20.4,50]-@a(0).center‖ ≥ 0",
        "‖[20.4,0]-@a′(2⁻).center‖ ≤ px(.5)",
        "∀ t ∈ [0,2), 0 ≤ ‖[20,50]-@a.center‖ ≤ px(79)",
        "∀ t ∈ [0,2), px(79) ≥ ‖@a(0).center-@a.center‖",
        "px(79) ≥ ‖@a(0)-@a(2⁻)‖",
    ] {
        fails(&artifact_case(claim), "E_VERIFY");
        let equal = claim
            .replace("px(.5)", "px(.8)")
            .replace("px(79)", "px(80)");
        check(&artifact_case(&equal), &[]).unwrap();
    }
    check(&artifact_case("px(49) < dist(@a(0),@b(0))"), &[]).unwrap();
    check(&artifact_case("‖[20.4,50]-@a(0).center‖ ≤ px(.5+.3)"), &[]).unwrap();
    fails(&artifact_case("px(50) < dist(@a(0),@b(0))"), "E_VERIFY");
    for claim in [
        "‖@a(0).center-[20.4,50]‖ ≤ px(.5)+0",
        "∀ t ∈ [0,2), ‖@a.center-[20,50]‖ ≤ px(50)+0",
        "‖@a(0)-@a(2⁻)‖ ≤ px(50)+0",
    ] {
        fails(&artifact_case(claim), "E_VERIFY_UNKNOWN");
    }
}

#[test]
fn observations_cannot_shadow_outer_quantifiers() {
    for prefix in [
        "∀ t ∈ [0,2), ∀ i:Fin(1)",
        "∀ t ∈ [0,2), i:Fin(1)",
        "∀ t:Fin(1), i:Fin(1)",
    ] {
        let claim = format!("{prefix} {{ let t = @a(0).x; @a(t).x = 20; }}");
        fails(&artifact_case(&claim), "E_PARSE");
    }
    fails(
        &artifact_case("∀ t ∈ [0,2), ∀ i:Fin(1) { let t = @a(0).x; @a.x = 20; }"),
        "E_PARSE",
    );
    check(
        &artifact_case("∀ i:Fin(1), i=0; ∀ t ∈ [0,2) { let i = @a.center; ‖i-[20,50]‖ ≤ 40; }"),
        &[],
    )
    .unwrap();
}

#[test]
fn ellipse_auto_radius_follows_the_active_axis_at_each_instant() {
    for (auto, base) in [("rx", "ry"), ("ry", "rx")] {
        let src = format!(
            r###"vela! 0.8;<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
    <ellipse cx="30" cy="30" {base}="10" id="a">
    <animate attributeName="{auto}" values="5;0" dur="1s" begin="1s"/>
    </ellipse>
    </svg> verify! artifact {{ @a(0) = @a(2⁻); }}"###
        );
        fails(&src, "E_VERIFY");
        check(&src.replace("5;0", "5;10"), &[]).unwrap();
        check(&src.replace("2⁻", "2"), &[]).unwrap();
        let velocity = src
            .replace("5;0", "15;20")
            .replace(
                r##"id="a">"##,
                &format!(r##"id="a"><animate attributeName="{base}" values="10;20" dur="2s"/>"##),
            )
            .replace("@a(", "@a′(");
        check(&velocity, &[]).unwrap();
        fails(&velocity.replace("15;20", "15;15"), "E_VERIFY");
    }
}

#[test]
fn explicit_radius_times_are_checked() {
    for time in ["noSuchTime", "0⁻", "-1", "1/0"] {
        fails(
            &artifact_case(&format!("@a({time}).r=2")),
            "E_VERIFY_UNKNOWN",
        );
    }
    check(
        &artifact_case(
            "@a.r=@a(0).r=@a(2⁻).r; ∀ t ∈ [0,2) { @a(t).r=2; ‖@a.center-@b.center‖ ≤ 10*@b(t).r; }",
        ),
        &[],
    )
    .unwrap();
}

#[test]
fn skew_anchors_cover_both_axes_and_reject_poles() {
    let src = r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
    <g id="x" transform="skewX(45)">
    <circle cx="0" cy="0" r="1"/>
    </g>
    <g id="y">
    <animateTransform attributeName="transform" type="skewY" values="0;45;0" dur="2s" repeatCount="indefinite"/>
    <circle cx="0" cy="0" r="1"/>
    </g>
    </svg>
    verify! artifact {
      @x(0)*[2,3] = [5,3];
      @y(1)*[2,3] = [2,5];
      ∀ t ∈ [0,2], ‖@y*[2,0]-@x*[2,0]‖ ≤ 2;
      @y(0) = @y(2⁻);
    }"###;
    check(src, &[]).unwrap();
    fails(&src.replace("≤ 2", "≤ 1.99"), "E_VERIFY");
    fails(&src.replace("skewX(45)", "skewX(90)"), "E_VERIFY_UNKNOWN");
    fails(
        &src.replace("0;45;0", "90;45;90")
            .replace("∀ t ∈ [0,2], ‖@y*[2,0]-@x*[2,0]‖ ≤ 2;", ""),
        "E_VERIFY_UNKNOWN",
    );
}

#[test]
fn skew_seam_uses_tangent_and_its_derivative() {
    let src = r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
    <g id="a">
    <animateTransform attributeName="transform" type="skewX" values="45;0;45" dur="2s" repeatCount="indefinite"/>
    <path d="M0 0 L0 1"/>
    </g>
    </svg>
    verify! artifact {@a(0) = @a(2⁻); ‖@a′(0)-@a′(2⁻)‖ ≤ 3.142;}"###;
    check(src, &[]).unwrap();
    fails(&src.replace("3.142", "3.141"), "E_VERIFY");
    fails(&src.replace("45;0;45", "45;0;0"), "E_VERIFY");
    check(&src.replace("skewX", "skewY").replace("L0 1", "L1 0"), &[]).unwrap();
}

#[test]
fn dash_phase_is_periodic_and_inherits_from_groups() {
    let src = r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
    <g id="jelly" stroke="red" stroke-dasharray="1 9">
    <path d="M0 0 L0 100">
    <animate attributeName="stroke-dashoffset" from="0" to="-120" dur="12s" repeatCount="indefinite"/>
    </path>
    </g>
    </svg>
    verify! artifact {@svg(0) ≈ @svg(12⁻); @jelly(0) = @jelly(12⁻);}"###;
    check(src, &[]).unwrap();
    check(&src.replace("1 9", "1,9,1,9").replace("-120", "10"), &[]).unwrap();
    check(&src.replace("1 9", "1 2 3"), &[]).unwrap();
    fails(
        &src.replace("1 9", "1 2 3").replace("-120", "6"),
        "E_VERIFY",
    );
    let e = fails(&src.replace("-120", "-119"), "E_VERIFY");
    let w = &e.details["verification"]["witness"]["comparison"];
    assert_eq!(w["attribute"], "stroke-dashoffset");
    assert_eq!(w["period"], "10");
    assert_eq!(w["difference"], "1");
    check(&src.replace("1 9", "0 0").replace("-120", "-119"), &[]).unwrap();
    check(&src.replace("1 9", "none").replace("-120", "-119"), &[]).unwrap();
}

#[test]
fn dash_interpolation_preserves_on_off_pairs_and_compares_interior_samples() {
    let src = r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
    <line x1="0" y1="0" x2="100" y2="0" stroke="blue" id="l">
    <animate attributeName="stroke-dasharray" values="1 9;3 7;1 9" dur="4s" repeatCount="indefinite"/>
    <animate attributeName="stroke-dashoffset" values="0;40" dur="4s" repeatCount="indefinite"/>
    </line>
    </svg>
    verify! artifact {@l(0) ≈ @l(4⁻); @l(1) = @l(3);}"###;
    check(src, &[]).unwrap();
    let e = fails(&src.replace("@l(3)", "@l(2)"), "E_VERIFY");
    assert_eq!(
        e.details["verification"]["witness"]["comparison"]["attribute"],
        "stroke-dasharray"
    );
    fails(&src.replace("0;40", "0;41"), "E_VERIFY");
    check(
        &src.replace("0;40", "0;41")
            .replace("@l(0) ≈ @l(4⁻); @l(1) = @l(3);", "‖@l(0)-@l(4⁻)‖ ≤ 0;"),
        &[],
    )
    .unwrap();
}

#[test]
fn state_unknown_locates_blocked_branch_and_suggests_independent_ids() {
    let src = r##"vela! 0.8;
    svg! "0 0 20 20" {
      defs! {filter! id=blur {feGaussianBlur! stdDeviation=2;}}
      g! id=bad filter="url(#blur)" {circle! 0 0 1 id=inside;}
      g! id=clear {rect! 0 0 4 5;}
    }
    verify! artifact {@svg(0) ≈ @svg(1⁻);}"##;
    let e = fails(src, "E_VERIFY_UNKNOWN");
    let d = &e.details["verification"]["diagnostic"];
    assert!(d["blocked_element"].as_str().unwrap().contains("#bad"));
    assert_eq!(d["local_objects"], json!(["clear"]));
    assert!(e.message.contains("@clear"));
    check(&src.replace("@svg", "@clear"), &[]).unwrap();
}

#[test]
fn near_equal_nonuniform_strokes_survive_rounding_under_skew() {
    let src = r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 120 60" width="120" height="60">
    <g transform="skewX(-22)">
    <g id="tentacle">
    <animateTransform attributeName="transform" type="scale" values="1.01 .98;1.2 1;1.01000000001 .98" dur="12s" repeatCount="indefinite"/>
    <path d="M0 0 Q2 20 9 44" stroke="red" fill="none" stroke-width="2">
    <animate attributeName="stroke-dasharray" values="1 9;1 9" dur="12s" repeatCount="indefinite"/>
    <animate attributeName="stroke-dashoffset" from="0" to="-120" dur="12s" repeatCount="indefinite"/>
    </path>
    </g>
    </g>
    </svg>
    verify! artifact {@svg(0) ≈ @svg(12⁻);}"###;
    check(src, &[]).unwrap();
    fails(&src.replace("-120", "-119"), "E_VERIFY");
    fails(&src.replace("1.01000000001", "1.5"), "E_VERIFY");
    fails(&src.replace("1 9;1 9", "1 9;1 8"), "E_VERIFY");
}

#[test]
fn relative_rotations_bound_arc_chord_error_between_knots() {
    // A quarter-circle and the straight chord have identical endpoints.
    // Their maximum distance is (1 - sqrt(.5))*10.
    let source = r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 40">
    <g id="a">
    <animateTransform attributeName="transform" type="rotate" from="0" to="90" dur="1s" repeatCount="indefinite"/>
    </g>
    <g id="b">
    <animateTransform attributeName="transform" type="translate" from="10 0" to="0 10" dur="1s" repeatCount="indefinite"/>
    </g>
    </svg>
    verify! artifact {∀ t ∈ [0,1), ‖@a*[10,0]-@b*[0,0]‖ ≤ 2.93;}"###;
    check(source, &[]).unwrap();
    let err = fails(&source.replace("2.93", "2.92"), "E_VERIFY");
    assert_eq!(err.details["verification"]["witness"]["t"], "0.5");
    fails(&source.replace(r##"to="90""##, r##"to="450""##), "E_VERIFY");
}

#[test]
fn curved_regions_use_certified_separation_and_winding() {
    let src = r#"vela! 0.8; svg! "0 0 100 60" {
      path! "M5 25 Q30 -5 60 25 Q30 55 5 25Z" id=leaf;
      path! "M5 5 H65 V50 H5 Z M15 15 V40 H45 V15 Z" id=ring;
      path! "M65 5 L80 10 M80 15 L95 20" id=lines;
      line! 30 25 60 12 id=pin;
    }
    verify! artifact {
      [30,25] ∈ @leaf(0);
      [20,2] ∉ @leaf(0);
      [10,20] ∈ @ring(0);
      [30,25] ∉ @ring(0);
      @leaf(0) ∩ @pin(0) ≠ ∅;
      dist(@leaf(0),@lines(0)) ≥ 5;
    }"#;
    check(src, &[]).unwrap();
    fails(&src.replace("V40 H45 V15", "H45 V40 H15"), "E_VERIFY");
    fails(&src.replace("[20,2]", "[30,25]"), "E_VERIFY");
}

#[test]
fn morphs_use_all_matched_controls_and_reject_incompatible_tracks() {
    let src = r###"vela! 0.8; <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 60">
    <path d="M10 12 Q50 10 80 12" id="scarf" fill="none" stroke="blue" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
    <animate attributeName="d" values="M10 12 Q50 10 80 12;M10 12 Q50 -8 80 12;M10 12 Q50 10 80 12" keyTimes="0;.25;1" dur="2s" repeatCount="indefinite"/>
    </path>
    </svg>
    verify! artifact {∀ t ∈ [0,2), @scarf.painted ⊆ svg.viewport;}"###;
    check(src, &[]).unwrap();
    let e = fails(&src.replace("50 -8", "50 -12"), "E_VERIFY");
    assert_eq!(e.details["verification"]["witness"]["t"], "0.5");
    fails(&src.replace("Q50 -8", "q50 -8"), "E_VERIFY_UNKNOWN");
    fails(&src.replace("Q50 -8 80 12", "L80 12"), "E_VERIFY_UNKNOWN");
}

#[test]
fn scaled_strokes_affine_disks_and_reversing_motion() {
    let src = r###"vela! 0.8; <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 60">
    <g id="a" transform="translate(30 20) matrix(1 0 .3 1 0 0)">
    <circle cx="0" cy="0" r="4" stroke="red" stroke-width="2">
    <animateTransform attributeName="transform" type="scale" values="1 .1;2 1;1 .1" dur="2s" repeatCount="indefinite"/>
    </circle>
    <polyline points="-8,0 0,-6 10,0" stroke="black" stroke-width="3" stroke-linecap="square" stroke-linejoin="bevel"/>
    </g>
    <g id="b" transform="skewX(15)">
    <polygon points="15,5 30,5 20,20" stroke="black"/>
    </g>
    </svg>
    verify! artifact {∀ t ∈ [0,2), @a.painted ∪ @b.painted ⊆ svg.viewport;}"###;
    check(src, &[]).unwrap();
    fails(
        &src.replace("translate(30 20)", "translate(-80 20)"),
        "E_VERIFY",
    );
    fails(&src.replace("skewX(15)", "skewX(90)"), "E_VERIFY_UNKNOWN");
}

#[test]
fn relative_regions_cancel_only_matching_isometries_at_the_same_time() {
    let src = r###"vela! 0.8; <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 60 60">
    <g stroke="red" stroke-width="2">
    <animateTransform attributeName="transform" type="rotate" from="0" to="360" dur="1s" repeatCount="indefinite"/>
    <rect x="1" y="1" width="5" height="5" id="a"/>
    <rect x="9" y="1" width="5" height="5" id="b"/>
    </g>
    </svg>
    verify! artifact {∀ t ∈ [0,1) {
        dist(@a,@b)=3;
        dist(@a.painted,@b.painted)=1;
        @a ∩ @b = ∅;
    }}"###;
    check(src, &[]).unwrap();
    fails(
        &src.replace("dist(@a,@b)=3", "dist(@a,@b(0))=3"),
        "E_VERIFY",
    );
    fails(
        &src.replace(r##"from="0" to="360""##, r##"from="1" to="2""##)
            .replace("rotate", "scale"),
        "E_VERIFY",
    );
}

#[test]
fn static_gradients_preserve_painted_geometry_and_stroke_width() {
    let src = r##"vela! 0.8;
    svg! "0 0 100 60" {
        defs! {
            linearGradient! id=base {stop! 0 #1248; stop! 1 red stop-opacity="25%";}
            radialGradient! id=ink href="#base";
            rect! 0 0 8 8 id=tile;
        }
        g! fill="url(#base)" {
            use! #tile x=8 y=10 id=a;
        }
        rect! 20 10 8 8 id=b fill="url(#ink)" stroke="url(#base)" stroke-width=4;
    }
    verify! artifact {
        @a(0).painted = @a(0);
        [24,14] ∈ @b(0).painted;
        dist(@a(0).painted,@b(0).painted) = 2;
        @b(0).painted ⊆ svg.viewport;
    }"##;
    check(src, &[]).unwrap();
    let outside = src
        .split("verify!")
        .next()
        .unwrap()
        .replace("rect! 20", "rect! 1")
        + "verify! artifact { @b(0) ⊆ svg.viewport; @b(0).painted ⊆ svg.viewport; }";
    let e = fails(&outside, "E_VERIFY");
    assert_eq!(e.details["verification"]["witness"]["objects"][0], "b");
}

#[test]
fn zero_and_mixed_gradient_alpha_never_invent_coverage() {
    let src = r##"vela! 0.8;
    svg! "0 0 100 60" {
        defs! {
            radialGradient! id=clear {stop! 0 #2220; stop! 1 red stop-opacity=0;}
            linearGradient! id=fade {stop! 0 transparent; stop! 1 #444;}
            linearGradient! id=empty;
            linearGradient! id=override href="#clear" {stop! 0 red;}
        }
        circle! 15 15 10 id=a fill="url(#clear)" stroke="url(#empty)";
        rect! 20 10 8 8 id=b fill="url(#fade)";
        rect! 20 10 8 8 id=c fill="url(#override)" stroke="url(#clear)" stroke-width=100;
        rect! 20 10 8 8 id=d fill="url(#override)" fill-opacity=0;
    }
    verify! artifact {
        @a(0).painted = ∅;
        @b(0).painted ⊆ svg.viewport;
        @c(0).painted = @c(0);
        @d(0).painted = ∅;
    }"##;
    check(src, &[]).unwrap();
    let probe = |claim: &str| {
        format!(
            "{} verify! artifact {{ {claim}; }}",
            src.split("verify!").next().unwrap()
        )
    };
    fails(&probe("[24,14] ∈ @b(0).painted"), "E_VERIFY_UNKNOWN");
    fails(
        &probe("@b(0).painted ⊆ svg.viewport").replace("rect! 20", "rect! -1"),
        "E_VERIFY_UNKNOWN",
    );
    fails(&probe("@a(0).painted ≠ ∅"), "E_VERIFY");
}

#[test]
fn animated_and_unresolved_gradients_remain_unknown() {
    for paint in [
        r#"<linearGradient id="g"><stop offset="0" stop-color="red"><animate attributeName="stop-opacity" from="0" to="1" dur="1s"/></stop></linearGradient>"#,
        r#"<linearGradient id="g"><animate attributeName="x1" from="0" to="1" dur="1s"/><stop offset="0" stop-color="red"/></linearGradient>"#,
        r##"<linearGradient id="g" href="#other"/><linearGradient id="other" href="#g"/>"##,
        r##"<linearGradient id="g" href="#missing"/>"##,
        r#"<radialGradient id="g" href="outside.svg#other"/>"#,
        r#"<pattern id="g"><rect width="2" height="2"/></pattern>"#,
    ] {
        let src = format!(
            r###"vela! 0.9;
            <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 60">
              <defs>{paint}</defs>
              <rect x="10" y="10" width="8" height="8" fill="url(#g)" id="a"/>
            </svg>
            verify! artifact {{ @a(0).painted ⊆ svg.viewport; }}"###
        );
        fails(&src, "E_VERIFY_UNKNOWN");
        check(&src.replace(".painted", ""), &[]).unwrap();
    }
}

#[test]
fn failed_velocity_reports_corresponding_root_vectors_and_difference() {
    let src = r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 50 50">
    <g transform="rotate(90)">
    <g id="drive">
    <animateTransform attributeName="transform" type="translate" values="0 0;2.999 0;6 0" dur="2s" repeatCount="indefinite"/>
    <rect x="1" y="2" width="3" height="4"/>
    </g>
    </g>
    </svg>
    verify! artifact { @drive′(0) = @drive′(2⁻); }"###;
    let err = fails(src, "E_VERIFY");
    let c = &err.details["verification"]["witness"]["comparison"];
    assert_eq!(c["times"], json!(["0", "2⁻"]));
    assert_eq!(c["local_points"], json!([["1", "2"], ["1", "2"]]));
    assert_eq!(c["values"][0][1]["display"], "2.999");
    assert_eq!(c["values"][1][1]["lo"], "3001/1000");
    assert_eq!(c["error"]["display"], "0.002");
    assert!(err.message.contains("[0, 2.999] vs [0, 3.001]"));
    check(
        &src.replace(
            "@drive′(0) = @drive′(2⁻)",
            "‖@drive′(0)-@drive′(2⁻)‖ ≤ .002",
        ),
        &[],
    )
    .unwrap();
}

#[test]
fn numerical_uncertainty_has_two_enclosures_and_no_witness() {
    let src = r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 50 50">
    <g id="drive">
    <animateTransform attributeName="transform" type="rotate" from="27.501974" to="387.501974" dur="1.3333333333333333" repeatCount="indefinite"/>
    <g transform="rotate(42)">
    <path d="M3 2L5 6"/>
    </g>
    </g>
    </svg>
    verify! artifact { @drive′(0) = @drive′(8⁻); }"###;
    let err = fails(src, "E_VERIFY_UNKNOWN");
    let claim = &err.details["verification"];
    assert!(claim.get("witness").is_none());
    let d = &claim["diagnostic"];
    assert_eq!(d["kind"], "numeric_precision");
    assert_eq!(d["comparison"]["values"].as_array().unwrap().len(), 2);
    assert_eq!(d["comparison"]["error"]["lo"], "0");
    assert_ne!(d["comparison"]["error"]["hi"], "0");
    assert_eq!(d["comparison"]["limit"], "0");
    assert!(err.message.contains(" vs "));
    check(
        &src.replace(
            "@drive′(0) = @drive′(8⁻)",
            "‖@drive′(0)-@drive′(8⁻)‖ ≤ .000001",
        ),
        &[],
    )
    .unwrap();
}

#[test]
fn visible_sets_follow_document_order_inherited_clips_and_group_opacity() {
    let src = r##"vela! 0.8;
    svg! "0 0 100 50" {
        defs! {clipPath! id=slot {rect! 0 0 60 30;}}
        rect! 0 0 100 50;
        g! clip-path="url(#slot)" transform="translate(20 5)" opacity=.6 {
            rect! -10 0 120 50 id=panel;
            rect! 10 0 10 50 id=bar;
        }
        rect! 40 0 10 50 opacity=.5;
        rect! 50 0 10 50 id=front;
    }
    verify! artifact {
        area(@panel(0).visible) = 1200;
        area(@panel(0).painted) = 6000;
        ∀ t ∈ [0,1) {
            let a = @panel.visible;
            [45,20] ∈ a;
            [75,20] ∈ a;
            [35,20] ∉ a;
            [15,20] ∉ a;
            a ∩ @front = ∅;
            a ⊆ svg.viewport;
            dist([55,15],a) = 5;
        }
    }"##;
    check(src, &[]).unwrap();
    fails(&src.replace("opacity=.5", "opacity=1"), "E_VERIFY");
    check(&src.replace("opacity=.5", "opacity=0"), &[]).unwrap();
}

#[test]
fn visible_clips_instances_and_gradient_alpha_are_conservative() {
    let src = r##"vela! 0.8;
    svg! "0 0 30 30" {
        defs! {
            linearGradient! 0 0 1 0 id=fade {stop! 0 red; stop! 1 blue;}
            rect! 0 0 20 20 id=tile;
            clipPath! id=cut transform="translate(5 0)" {rect! 0 0 5 20 fill=none;}
        }
        rect! -5 0 50 30 id=sheet;
        g! clip-path="url(#cut)" {use! href="#tile" x=2 fill="url(#fade)";}
    }
    verify! artifact {area(@sheet(0).visible) = 800; @tile(0).visible = ∅;}"##;
    check(src, &[]).unwrap();
    let faded = src
        .replace("stop! 0 red", "stop! 0 red stop-opacity=.9")
        .replace("stop! 1 blue", "stop! 1 blue stop-opacity=.8");
    check(&faded.replace("= 800", "= 900"), &[]).unwrap();
    fails(
        &src.replace("stop! 0 red", "stop! 0 red stop-opacity=.5"),
        "E_VERIFY_UNKNOWN",
    );
    fails(
        &src.replace(
            "clipPath! id=cut",
            "clipPath! clipPathUnits=objectBoundingBox id=cut",
        ),
        "E_VERIFY_UNKNOWN",
    );
}

#[test]
fn visible_moving_cover_checks_interior_and_one_sided_limits() {
    let src = r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 40">
    <circle cx="12" cy="12" r="4" id="dot"/>
    <rect x="20" y="0" width="10" height="30" id="door">
    <animate attributeName="x" values="20;7" dur="2s" repeatCount="indefinite"/>
    </rect>
    </svg>
    verify! artifact {
        @dot(2⁻).visible = ∅;
        [12,12] ∈ @dot(2).visible;
        ∀ t ∈ [0,1), [12,12] ∈ @dot.visible;
    }"###;
    check(src, &[]).unwrap();
    let err = fails(&src.replace("[0,1)", "[0,2)"), "E_VERIFY");
    assert!(err.details["verification"]["witness"]["t"].is_string());
    fails(
        &src.replace(r##"id="door""##, r##"id="door" mask="url(#bad)""##),
        "E_VERIFY_UNKNOWN",
    );
}

#[test]
fn composited_frames_accept_repeated_content_and_expose_a_wrong_tile() {
    let src = r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 180 90">
    <g id="road">
    <animateTransform attributeName="transform" type="translate" from="0 0" to="-180 0" dur="1s" repeatCount="indefinite"/>
    <rect x="50" y="30" width="40" height="40" fill="red" id="a"/>
    <rect x="230" y="30" width="40" height="40" fill="red" id="b"/>
    </g>
    </svg>
    verify! artifact {svg(0) = svg(1⁻);}"###;
    let report = check(src, &[]).unwrap();
    assert_eq!(
        report["claims"][0]["state_checks"][0]["max_difference"],
        "0"
    );
    fails(
        &src.replace("svg(0) = svg(1⁻)", "@svg(0) = @svg(1⁻)"),
        "E_VERIFY",
    );
    let bad = src.replace(r##"x="230""##, r##"x="290""##);
    let err = fails(&bad, "E_VERIFY");
    let c = &err.details["verification"]["witness"]["comparison"];
    assert_eq!(c["attribute"], "composite");
    assert_eq!(c["difference"], "1");
    assert_eq!(c["point"], json!(["50", "30"]));
    assert_eq!(c["sources"], json!(["#a", null]));
    check(&bad.replace("1⁻", "1"), &[]).unwrap();
    fails(&src.replace("1⁻", "0⁻"), "E_VERIFY_UNKNOWN");
}

#[test]
fn frame_paint_is_premultiplied_and_applies_group_opacity_once() {
    let src = r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10">
    <g opacity=".5">
    <rect x="0" y="0" width="10" height="10" fill="red"/>
    <rect x="0" y="0" width="10" height="10" fill="black">
    <animate attributeName="fill" values="#000000;#020000" dur="1s" repeatCount="indefinite"/>
    </rect>
    </g>
    </svg>
    verify! artifact {svg(0) ≈ svg(1⁻);}"###;
    check(src, &[]).unwrap();
    fails(&src.replace("≈", "="), "E_VERIFY");
    fails(&src.replace("#020000", "#030000"), "E_VERIFY");
    check(
        &src.replace(r##"opacity=".5""##, r##"opacity="0""##)
            .replace("≈", "="),
        &[],
    )
    .unwrap();
    let covered = src
        .replace("≈", "=")
        .replace(r##"</svg>"##, r##"<rect width="10" height="10"/></svg>"##);
    check(&covered, &[]).unwrap();
}

#[test]
fn frame_equal_inputs_cover_curves_but_unsupported_effects_stay_unknown() {
    let src = r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
    <g id="turn">
    <animateTransform attributeName="transform" type="rotate" from="0" to="360" dur="2s" repeatCount="indefinite"/>
    <circle cx="20" cy="20" r="10"/>
    </g>
    </svg>
    verify! artifact {svg(0) = svg(2⁻);}"###;
    let r = check(src, &[]).unwrap();
    assert_eq!(
        r["claims"][0]["state_checks"][0]["method"],
        "identical_animation_inputs"
    );
    let e = fails(
        &src.replace(r##"g id="turn""##, r##"g id="turn" filter="url(#fx)""##),
        "E_VERIFY_UNKNOWN",
    );
    let d = &e.details["verification"]["diagnostic"];
    assert_eq!(d["comparison"]["attribute"], "composite");
    assert_eq!(d["blocked_element"], "g#turn");
}

#[test]
fn frame_culling_tracks_visible_instances_and_respects_opacity_groups() {
    let src = r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
    <g>
    <animateTransform attributeName="transform" type="translate" from="0 0" to="-100 0" dur="1s" repeatCount="indefinite"/>
    <circle cx="20" cy="20" r="10"/>
    <circle cx="120" cy="20" r="10"/>
    </g>
    <circle cx="25" cy="70" r="5">
    <animate attributeName="cx" from="25" to="55" dur="1s" repeatCount="indefinite"/>
    </circle>
    <rect x="10" y="50" width="80" height="40" fill="red"/>
    </svg>
    verify! artifact {svg(0) = svg(1⁻);}"###;
    let r = check(src, &[]).unwrap();
    assert_eq!(
        r["claims"][0]["state_checks"][0]["method"],
        "identical_visible_layers"
    );
    fails(
        &src.replace(r##"fill="red"/>"##, r##"fill="red" opacity=".9"/>"##),
        "E_VERIFY",
    );
    fails(
        &src.replace(
            r##"<rect x="10" y="50" width="80" height="40" fill="red"/>"##,
            r##"<g opacity=".1"><rect x="10" y="50" width="80" height="40" fill="red"/></g>"##,
        ),
        "E_VERIFY",
    );
}

#[test]
fn singular_layers_and_unfilled_lines_cannot_occlude() {
    let src = r#"vela! 0.8;
    svg! "0 0 20 20" {
        rect! 0 0 20 20 id=back;
        path! "M0 10H20" id=flat;
        g! transform="scale(0 1)" id=gone {rect! 0 0 20 20;}
    }
    verify! artifact {
        @flat(0).visible = ∅;
        @gone(0).visible = ∅;
        [0,10] ∈ @back(0).visible;
    }"#;
    check(src, &[]).unwrap();
}

#[test]
fn curved_composite_points_may_refute_but_never_certify() {
    let src = r###"vela! 0.8;
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 80 80">
    <rect x="0" y="0" width="80" height="80" fill="red"/>
    <circle cx="20" cy="30" r="5" fill="red">
    <animate attributeName="cx" values="20;60" dur="1s" repeatCount="indefinite"/>
    </circle>
    </svg>
    verify! artifact {svg(0) = svg(1⁻);}"###;
    fails(src, "E_VERIFY_UNKNOWN");
    let e = fails(
        &src.replace(r##"r="5" fill="red""##, r##"r="5" fill="blue""##),
        "E_VERIFY",
    );
    assert_eq!(
        e.details["verification"]["witness"]["comparison"]["method"],
        "composite_point_witness"
    );
}

#[test]
fn shifted_clocks_keep_the_base_reset_and_one_sided_velocity() {
    let src = r###"vela! 0.8;
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 60" width="100" height="60">
    <g id="early">
    <animateTransform attributeName="transform" type="translate" begin="-500ms" dur="2s" values="0;10;0" repeatCount="indefinite"/>
    <circle cx="0" cy="0" r="2"/>
    </g>
    <g id="late" transform="translate(30 5)">
    <animateTransform attributeName="transform" type="translate" begin="1s" dur="2s" values="0;10" repeatCount="indefinite"/>
    <circle cx="0" cy="0" r="2"/>
    </g>
    <line x1="4" y1="2" x2="9" y2="8" id="wire">
    <animate attributeName="x2" values="0;8" begin="1s" dur="2s" repeatCount="indefinite"/>
    </line>
    <path d="M1 0L3 0" id="snare">
    <animate attributeName="d" values="M1 0L4 0;M1 0L8 0" begin="1s" dur="2s" repeatCount="indefinite"/>
    </path>
    <circle cx="20" cy="10" r="5" id="p">
    <animate attributeName="cx" values="0;10;0" begin="-500ms" dur="2s" repeatCount="indefinite"/>
    </circle>
    </svg>
verify! artifact {
  @early(0)*[0,0] = [5,0];
  @early(0) = @early(2⁻);
  @early′(0) = @early′(2⁻);
  @late(1⁻)*[0,0] = [30,5];
  @late(1)*[0,0] = [0,0];
  @late(3⁻)*[0,0] = [10,0];
  @late(3)*[0,0] = [0,0];
  @late′(0) = @late′(1⁻);
  @wire(1⁻).end = [9,8];
  @wire(1).end = [0,8];
  @snare(1⁻).end = [3,0];
  @snare(1).end = [4,0];
  @p(0).center = [5,10];
  @p′(.5⁻).center = [10,0];
  @p′(.5).center = [-10,0];
  @p.r = 5;
  ∀ t ∈ [0,4), ‖@p′.center‖ ≤ 10;
  ∀ t ∈ [0,4), ‖@p.center-[5,10]‖ ≤ 5;
  ∀ t ∈ [0,4), @wire.end ∈ svg.viewport;
}"###;
    check(src, &[]).unwrap();
    fails(
        &src.replace("@early′(0) = @early′(2⁻)", "@early′(.5) = @early′(.5⁻)"),
        "E_VERIFY",
    );
    fails(&src.replace("@late′(1⁻)", "@late′(1)"), "E_VERIFY");
    fails(
        &src.replace("‖@p′.center‖ ≤ 10", "‖@p′.center‖ ≤ 9"),
        "E_VERIFY",
    );
}

#[test]
fn offset_motion_is_not_cancelled_by_matching_periods() {
    let src = r###"vela! 0.8;
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 60 60">
    <g id="a">
    <animateTransform attributeName="transform" type="translate" from="0" to="20" dur="2s" begin="-.25s" repeatCount="indefinite"/>
    </g>
    <g id="b">
    <animateTransform attributeName="transform" type="translate" from="0" to="20" dur="2s" begin="-2.25s" repeatCount="indefinite"/>
    </g>
    </svg>
verify! artifact {
  ∀ t ∈ [0,5), ‖@a*[0,0]-@b*[0,0]‖ ≤ 0;
  @a(1.75⁻)*[0,0] = [20,0];
  @a(1.75)*[0,0] = [0,0];
}"###;
    check(src, &[]).unwrap();
    fails(&src.replace("-2.25s", "-2.5s"), "E_VERIFY");
    fails(&src.replace("-2.25s", "click"), "E_VERIFY_UNKNOWN");
    let spline = src
        .replace(
            r##"from="0""##,
            r##"calcMode="spline" keySplines=".2 0 .8 1" from="0""##,
        )
        .replace("-2.25s", "-.25s");
    check(&spline, &[]).unwrap();
}

#[test]
fn static_patterns_keep_phase_and_never_imply_filled_holes() {
    let src = r###"vela! 0.8;
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
    <defs>
    <pattern id="tile" width=".1" height=".1" patternUnits="userSpaceOnUse">
    <circle cx=".02" cy=".02" r=".01" fill="red"/>
    </pattern>
    <pattern id="dots" href="#tile"/>
    </defs>
    <g id="paper">
    <animateTransform attributeName="transform" type="translate" from="0" to=".1" dur="1s" repeatCount="indefinite"/>
    <rect x="10" y="10" width="10" height="10" fill="url(#dots)"/>
    </g>
    </svg>
verify! artifact { @paper(0) ≈ @paper(1⁻); @paper(0).painted ⊆ svg.viewport; }"###;
    check(src, &[]).unwrap();
    for bad in [
        src.replace(r##"to=".1""##, r##"to=".05""##),
        src.replace(
            r##"fill="red"/>"##,
            r##"fill="red"><animate attributeName="opacity" from="0" to="1" dur="1s"/></circle>"##,
        ),
        src.replace(r##"href="#tile""##, r##"href="#dots""##),
        src.replace(r##"fill="red"/>"##, r##"fill="red" filter="url(#fx)"/>"##),
        src.replace(
            "@paper(0).painted ⊆ svg.viewport",
            "[11,11] ∈ @paper(0).painted",
        ),
    ] {
        fails(&bad, "E_VERIFY_UNKNOWN");
    }
}

#[test]
fn dynamic_clips_compare_complete_tracks_and_can_reject_unrelated_covers() {
    let src = r###"vela! 0.8;
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 140 80">
    <path d="M10 10 Q40 0 60 10 L60 60 H10Z" id="border">
    <animate attributeName="d" values="M10 10 Q40 0 60 10 L60 60 H10Z;M10 20 Q40 5 60 20 L60 60 H10Z" dur="2s" repeatCount="indefinite"/>
    </path>
    <clipPath id="clip">
    <path d="M10 10 Q40 0 60 10 L60 60 H10Z">
    <animate attributeName="d" values="M10 10 Q40 0 60 10 L60 60 H10Z;M10 20 Q40 5 60 20 L60 60 H10Z" dur="2s" repeatCount="indefinite"/>
    </path>
    </clipPath>
    <path d="M30 0L30 72" fill="none" stroke="red" stroke-width="3" stroke-linecap="round" stroke-linejoin="round" id="band" clip-path="url(#clip)"/>
    <rect x="95" y="50" width="20" height="15">
    <animate attributeName="opacity" values="0;1;0" dur="2s" repeatCount="indefinite"/>
    </rect>
    <line x1="110" y1="20" x2="130" y2="20" stroke="red" stroke-dasharray="2 3"/>
    </svg>
verify! artifact {
  ∀ t ∈ [0,2) {
    @band.visible ⊆ @border;
    @band.visible ≠ ∅;
  }
}"###;
    check(src, &[]).unwrap();
    fails(&src.replace(r#"clip-path="url(#clip)""#, ""), "E_VERIFY");
    fails(
        &src.replace(
            r##"<line x1="110""##,
            r##"<rect width="90" height="80"/><line x1="110""##,
        ),
        "E_VERIFY",
    );
    for changed in [
        src.replace(
            r##"clipPath id="clip""##,
            r##"clipPath id="clip" transform="translate(0 -5)""##,
        ),
        src.replacen(r##"dur="2s""##, r##"dur="2s" begin="-.5s""##, 1),
        src.replacen(
            r##"dur="2s""##,
            r##"dur="2s" calcMode="spline" keySplines="0 0 1 .5""##,
            1,
        ),
        src.replace(
            r##"clipPath id="clip""##,
            r##"clipPath id="clip" clipPathUnits="objectBoundingBox""##,
        ),
    ] {
        assert!(check(&changed, &[]).is_err());
    }
}

#[test]
fn adaptive_contour_bounds_include_interiors_and_real_endpoints() {
    let src = r#"vela! 0.8;
svg! "0 0 120 90" {
  path! "M0 0 Q50 100 100 0" id=a;
  path! "M25 45 H26" id=b;
}
verify! artifact {dist(@a(0),@b(0)) ≥ 7;}"#;
    let err = fails(src, "E_VERIFY");
    let w = &err.details["verification"]["witness"]["comparison"];
    assert_eq!(w["closest"]["points"].as_array().unwrap().len(), 2);
    assert_eq!(w["closest"]["time"], "0");
    assert!(w["violation_lower"].is_string());
    check(&src.replace("≥ 7", "≥ 3"), &[]).unwrap();
    fails(
        &src.replace("100 0", "100 0Z").replace("25 45", "25 20"),
        "E_VERIFY",
    );
}

#[test]
fn translucent_blends_preserve_support_only_without_opacity_overrides() {
    let src = r#"vela! 0.8;
svg! "0 0 60 60" {
  circle! 20 20 5 id=a;
  rect! 0 0 60 60 opacity=.25 style="mix-blend-mode: screen;";
}
verify! artifact { [20,20] ∈ @a(0).visible; }"#;
    check(src, &[]).unwrap();
    for bad in [
        src.replace("screen;", "screen;opacity:1"),
        src.replace("opacity=.25", "opacity=1"),
        src.replace("screen;", "plus-lighter;"),
    ] {
        fails(&bad, "E_VERIFY_UNKNOWN");
    }
}

#[test]
fn transform_priority_cannot_be_inferred_from_order_alone() {
    let src = r###"vela! 0.8;
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 60 60">
    <g id="arm">
    <animateTransform attributeName="transform" type="translate" begin="1s" from="0" to="10" dur="1s" repeatCount="indefinite"/>
    <animateTransform attributeName="transform" type="scale" begin="0s" from="1" to="2" dur="1s" repeatCount="indefinite" additive="sum"/>
    </g>
    </svg>
verify! artifact { @arm(1.5)*[2,0] = [8,0]; }"###;
    fails(src, "E_VERIFY_UNKNOWN");
    check(&src.replace(r##"begin="0s""##, r##"begin="1s""##), &[]).unwrap();
}

#[test]
fn oblique_clearance_uses_the_entire_curve_on_both_sides_of_the_limit() {
    // Rotate a horizontal line and a quadratic by the same 3-4-5
    // rotation. The unique closest pair occurs at the two midpoints.
    let src = r#"vela! 0.8;
svg! "0 0 400 300" {
  path! "M192 164 Q172 124 128 116" id=a;
  line! 207.6 143.2 143.6 95.2 id=b;
}
verify! artifact {
  dist(@a(0),@b(0)) ≥ 15.75;
  dist(@b(0),@a(0)) ≤ 16;
}"#;
    check(src, &[]).unwrap();
    let err = fails(&src.replace("≥ 15.75", "> 16"), "E_VERIFY");
    let pair = &err.details["verification"]["witness"]["comparison"]["closest"];
    assert_eq!(pair["distance"]["hi"], "16");
    assert_eq!(pair["points"][0]["parameter"], 0.5);
    assert_eq!(pair["points"][1]["parameter"], 0.5);
}

#[test]
fn curved_containment_checks_edges_and_the_interior_of_a_morph() {
    let src = r###"vela! 0.8;
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
    <path d="M0 0Q50 100 100 0V100H0Z" id="sheet"/>
    <path d="M8 35H12V40H8Z" id="mark">
    <animate attributeName="d" values="M8 35H12V40H8Z;M88 35H92V40H88Z" dur="1s" repeatCount="indefinite"/>
    </path>
    <path d="M8 35H92V70H8Z" id="bridge"/>
    <circle cx="50" cy="75" r="8" id="dot"/>
    </svg>
verify! artifact {
  @mark(0) ⊆ @sheet(0);
  @mark(1⁻) ⊆ @sheet(1⁻);
  @sheet(0) ⊇ @dot(0);
}"###;
    check(src, &[]).unwrap();
    // Every corner lies in the sheet, but the top edge cuts the indentation.
    fails(&src.replace("@mark(0)", "@bridge(0)"), "E_VERIFY");
    let err = fails(
        &src.replace("@mark(0) ⊆ @sheet(0)", "∀ t ∈ [0,1), @mark ⊆ @sheet"),
        "E_VERIFY",
    );
    assert_eq!(err.details["verification"]["witness"]["t"], json!("0.5"));
}

#[test]
fn common_progress_needs_the_same_clock_and_includes_the_pen() {
    let src = r###"vela! 0.8;
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 100" stroke-linejoin="round">
    <path d="M0 10Q20 0 40 10V70H0Z" id="sheet">
    <animate attributeName="d" values="M0 10Q20 0 40 10V70H0Z;M100 10Q120 0 140 10V70H100Z" dur="1s" repeatCount="indefinite"/>
    </path>
    <path d="M3 30H10V40H3Z" id="mark" stroke="red" stroke-width="2">
    <animate attributeName="d" values="M3 30H10V40H3Z;M103 30H110V40H103Z" dur="1s" repeatCount="indefinite"/>
    </path>
    </svg>
verify! artifact { ∀ t ∈ [0,1000), @mark.visible ⊆ @sheet; }"###;
    check(src, &[]).unwrap();
    let claim = src.replace(
        "∀ t ∈ [0,1000), @mark.visible ⊆ @sheet",
        "@mark(.5) ⊆ @sheet(.5)",
    );
    fails(
        &claim.replacen(r##"dur="1s""##, r##"dur="5s""##, 1),
        "E_VERIFY",
    );
    fails(&claim.replace("@mark(.5)", "@mark(0)"), "E_VERIFY");
    let thick = src
        .replace(r##"stroke-width="2""##, r##"stroke-width="12""##)
        .replace(
            "∀ t ∈ [0,1000), @mark.visible ⊆ @sheet",
            "@mark(.5).painted ⊆ @sheet(.5)",
        );
    assert!(check(&thick, &[]).is_err());
}

#[test]
fn visible_upper_bounds_use_the_instance_space_of_the_clip() {
    let src = r#"vela! 0.8;
svg! "0 0 100 80" {
  defs! {clipPath! id=window transform="translate(2 0)" {rect! 0 0 12 30 id=box;}}
  rect! 20 0 15 40 id=limit fill=none;
  g! transform="translate(20 0)" clip-path="url(#window)" {rect! 0 0 60 50 id=photo;}
}
verify! artifact { @photo(0).visible ⊆ @limit(0); @box(0) ⊆ svg.viewport; }"#;
    check(src, &[]).unwrap();
    fails(
        &src.replace("translate(20 0)", "translate(40 0)"),
        "E_VERIFY",
    );
    fails(
        &src.replace("translate(2 0)", "translate(12 0)"),
        "E_VERIFY",
    );
    fails(
        &src.replace("id=window", "id=window clipPathUnits=objectBoundingBox"),
        "E_VERIFY_UNKNOWN",
    );
}

#[test]
fn repeated_instances_preserve_paint_order_and_detect_subpixel_seams() {
    let src = r###"vela! 0.8;
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 60">
    <defs>
    <linearGradient x1="0" y1="0" x2="0" y2="1" id="sky">
    <stop offset="0" stop-color="#FFF"/>
    <stop offset="1" stop-color="#CCC"/>
    </linearGradient>
    <g id="tile">
    <path d="M10 10H90V50H10Z" fill="red"/>
    </g>
    </defs>
    <rect x="0" y="0" width="100" height="60" fill="url(#sky)"/>
    <rect x="0" y="0" width="100" height="60" fill="white"/>
    <g id="road">
    <animateTransform attributeName="transform" type="translate" from="0 0" to="-100 0" dur="1s" repeatCount="indefinite"/>
    <use href="#tile"/>
    <use href="#tile" x="100"/>
    </g>
    </svg>
verify! artifact {svg(0) ≈ svg(1⁻);}"###;
    let r = check(src, &[]).unwrap();
    assert_eq!(r["claims"][0]["state_checks"][0]["scrolling_groups"], 1);
    let err = fails(
        &src.replace(r##"x="100""##, r##"x="100.0000000000001""##),
        "E_VERIFY",
    );
    let w = &err.details["verification"]["witness"]["comparison"];
    assert_eq!(w["tile_offset_delta"], json!(["0.0000000000001", "0"]));
    assert_eq!(w["channel"], "g");
    let layered = src
        .replace(
            r##"</defs>"##,
            r##"<g id="top"><path d="M10 10H90V50H10Z" fill="blue"/></g></defs>"##,
        )
        .replace(
            r##"<use href="#tile"/>"##,
            r##"<use href="#tile"/> <use href="#top"/>"##,
        )
        .replace(
            r##"<use href="#tile" x="100"/>"##,
            r##"<use href="#tile" x="100"/> <use href="#top" x="100"/>"##,
        );
    check(&layered, &[]).unwrap();
    let reordered = layered.replace(
        r##"<use href="#tile" x="100"/> <use href="#top" x="100"/>"##,
        r##"<use href="#top" x="100"/> <use href="#tile" x="100"/>"##,
    );
    for bad in [
        reordered,
        src.replace(r##"x="100""##, r##"x="100" opacity=".5""##),
        src.replace(r##"g id="road""##, r##"g id="road" clip-path="url(#cut)""##),
        src.replace(
            r##"<use href="#tile"/>"##,
            r##"<use href="#tile" x="-1"/>"##,
        ),
        src.replace(r##"</svg>"##, r##"<use href="#road" x="60"/></svg>"##),
        src.replace(r##"x="100""##, r##"x="100.0000000000001""##)
            .replace(
                r##"<rect x="0" y="0" width="100" height="60" fill="white"/>"##,
                "",
            ),
    ] {
        assert!(check(&bad, &[]).is_err());
    }
}

#[test]
fn frame_dash_period_is_local_and_preserves_odd_pattern_parity() {
    let src = r###"vela! 0.8;
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 30">
    <path d="M0 10H90" stroke="red" stroke-dasharray="2 3 4">
    <animate attributeName="stroke-dashoffset" from="0" to="-18" dur="1s" repeatCount="indefinite"/>
    </path>
    </svg>
verify! artifact {svg(0) = svg(1⁻);}"###;
    check(src, &[]).unwrap();
    fails(
        &src.replace(r##"to="-18""##, r##"to="-9""##),
        "E_VERIFY_UNKNOWN",
    );
    fails(
        &src.replace(r#"stroke-dasharray="2 3 4""#, ""),
        "E_VERIFY_UNKNOWN",
    );
}

#[test]
fn moving_fill_must_stay_nonempty_between_keyframes() {
    let src = r###"vela! 0.8; <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
    <polygon points="10,50 90,50 50,90" id="a">
    <animate attributeName="points" values="10,50 90,50 50,90;10,50 90,50 50,10" dur="2s" repeatCount="indefinite"/>
    </polygon>
    </svg> verify! artifact { ∀ t ∈ [0,2), @a.visible ≠ ∅; }"###;
    for field in ["visible", "painted"] {
        let case = src.replace("visible", field);
        let err = fails(&case, "E_VERIFY");
        assert_eq!(err.details["verification"]["witness"]["t"], 1);
        check(&case.replace("50,10", "50,60"), &[]).unwrap();
        check(&case.replace("≠ ∅", "⊆ svg.viewport"), &[]).unwrap();
        check(
            &case.replace("∀ t ∈ [0,2), @a.", "@a(1).").replace('≠', "="),
            &[],
        )
        .unwrap();
        check(
            &case.replace(
                r##"id="a""##,
                r##"id="a" stroke="blue" stroke-linejoin="round""##,
            ),
            &[],
        )
        .unwrap();
    }
    let early = src.replace("50,90", "50,60").replace("50,10", "50,20");
    let err = fails(&early, "E_VERIFY");
    assert_eq!(err.details["verification"]["witness"]["time_exact"], "0.5");
    // A collapse at 2/3 cannot be sampled exactly by bisection.
    let third = early.replace("50,20", "50,30");
    for field in ["visible", "painted"] {
        let err = fails(&third.replace("visible", field), "E_VERIFY");
        assert_eq!(err.details["verification"]["witness"]["time_exact"], "2/3");
    }
    let path = src
        .replace(
            r##"polygon points="10,50 90,50 50,90""##,
            r##"path d="M10 50L90 50L50 90Z""##,
        )
        .replace(
            r##"attributeName="points" values="10,50 90,50 50,90;10,50 90,50 50,10""##,
            r##"attributeName="d" values="M10 50L90 50L50 90Z;M10 50L90 50L50 10Z""##,
        );
    fails(&path.replace("</polygon>", "</path>"), "E_VERIFY");
}

#[test]
fn gradient_pose_checks_the_effective_mapping() {
    let src = r###"vela! 0.8; <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
    <defs>
    <linearGradient id="base" gradientUnits="userSpaceOnUse" x1="0" x2="100">
    <stop offset="0" stop-color="red"/>
    <stop offset="1" stop-color="blue"/>
    </linearGradient>
    <linearGradient id="g" href="#base"/>
    </defs>
    <rect x="0" y="10" width="20" height="20" id="a" fill="url(#g)">
    <animate attributeName="x" values="0;60" dur="1s" repeatCount="indefinite"/>
    <animateTransform attributeName="transform" type="translate" values="60 0;0 0" dur="1s" repeatCount="indefinite"/>
    </rect>
    </svg> verify! artifact { @a(0) = @a(1⁻); }"###;
    for op in ["=", "≈"] {
        let err = fails(&src.replace(" = ", &format!(" {op} ")), "E_VERIFY");
        let cmp = &err.details["verification"]["witness"]["comparison"];
        assert_eq!(cmp["points"][0][0], "70");
        assert_eq!(cmp["points"][1][0], "70");
        assert_eq!(cmp["channel"], "r");
        assert_eq!(cmp["values"][0], "0.9");
        assert_eq!(cmp["values"][1], "0.3");
        assert_eq!(cmp["gradient_chain"][1], "base");
    }
    check(&src.replace("@a(0) = @a(1⁻)", "‖@a(0)-@a(1⁻)‖ ≤ 0"), &[]).unwrap();
    check(&src.replace("1⁻", "1"), &[]).unwrap();
    check(&src.replace("userSpaceOnUse", "objectBoundingBox"), &[]).unwrap();
    check(&src.replace("blue", "red"), &[]).unwrap();
    check(
        &src.replace(r##"x1="0" x2="100""##, r##"x1="0" y1="0" x2="0" y2="100""##),
        &[],
    )
    .unwrap();
    let transformed = src.replace(
        r##"id="g" href"##,
        r##"id="g" gradientTransform="scale(2)" href"##,
    );
    let err = fails(&transformed, "E_VERIFY");
    assert_eq!(
        err.details["verification"]["witness"]["comparison"]["values"][1],
        "0.65"
    );
    // Rigid motion carries the paint and geometry together. Its displacement
    // is allowed by the approximate pose comparison, but not by exact equality.
    let rigid = src.replace("0;60", "0;0").replace("60 0;0 0", "0.1 0;0 0");
    check(&rigid.replace(" = ", " ≈ "), &[]).unwrap();
    fails(&rigid, "E_VERIFY");
}

#[test]
fn clip_inherits_styles_from_definition_and_coordinates_from_instance() {
    let src = r#"vela! 0.8; svg! "0 0 100 100" {
        defs! visibility=hidden {
            clipPath! id=c { rect! 0 0 20 20; }
        }
        rect! 0 0 20 20 id=a clip-path="url(#c)" transform="translate(40 0)";
    } verify! artifact { [50,10] ∈ @a(0).visible; }"#;
    let err = fails(src, "E_VERIFY");
    let cause = &err.details["verification"]["witness"]["empty_paint"];
    assert_eq!(cause["definition"], "c");
    assert_eq!(cause["declared_on"], "defs");
    assert_eq!(cause["value"], "hidden");
    check(
        &src.replace("[50,10] ∈ @a(0).visible", "@a(0).visible = ∅"),
        &[],
    )
    .unwrap();
    check(&src.replace("id=c", "id=c visibility=visible"), &[]).unwrap();
    check(&src.replace("20 20;", "20 20 visibility=visible;"), &[]).unwrap();
    check(
        &src.replace("visibility=hidden", "")
            .replace("id=a", "id=a clip-rule=evenodd"),
        &[],
    )
    .unwrap();
    let even = src.replace("visibility=hidden", "clip-rule=evenodd");
    check(&even, &[]).unwrap();
    let contour = even.replace("rect! 0 0 20 20;", r#"path! "M0 0H20V20H0Z";"#);
    fails(&contour, "E_VERIFY_UNKNOWN");
    check(&contour.replace("id=c", "id=c clip-rule=nonzero"), &[]).unwrap();
}

#[test]
fn gradient_transform_must_be_invertible_after_href_resolution() {
    let src = r##"vela! 0.8; svg! "0 0 100 100" {
        defs! {
            linearGradient! id=base gradientTransform="scale(0)" { stop! 0 red; stop! 1 blue; }
            linearGradient! id=g href="#base";
        }
        rect! 0 0 20 20 id=a fill="url(#g)";
    } verify! artifact { [10,10] ∈ @a(0).visible; }"##;
    for bad in ["scale(0)", "translate(2) scale(1 0)", "matrix(1 2 2 4 0 0)"] {
        for field in ["painted", "visible"] {
            let case = src.replace("scale(0)", bad).replace("visible", field);
            let err = fails(&case, "E_VERIFY");
            let paint = &err.details["verification"]["witness"]["empty_paint"];
            assert_eq!(paint["definition"], "base");
            assert_eq!(paint["gradientTransform"], bad);
            check(&case.replace("∈", "∉"), &[]).unwrap();
        }
    }
    check(
        &src.replace("id=g href", "id=g gradientTransform=\"scale(2)\" href"),
        &[],
    )
    .unwrap();
    check(&src.replace("scale(0)", "rotate(45) scale(-1 2)"), &[]).unwrap();
    check(
        &src.replace("id=a", "id=a stroke=blue stroke-width=2")
            .replace("[10,10]", "[0,10]"),
        &[],
    )
    .unwrap();
    let stroked = src.replace("id=a", "id=a stroke=blue stroke-width=2");
    fails(&stroked, "E_VERIFY");
    check(&stroked.replace("∈", "∉"), &[]).unwrap();
    let err = fails(&src.replace("scale(0)", "skewX(90)"), "E_VERIFY_UNKNOWN");
    assert!(err.message.contains("#base gradientTransform"));
}
