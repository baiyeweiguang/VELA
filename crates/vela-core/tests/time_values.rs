//! Time, interpolation and transforms use ordinary expressions in every target.
use serde_json::{json, Value};
use vela_core::{
    frontend::format_source,
    scene::{output, Stats, Time},
    Execution, Options, Output,
};

fn value(code: &str, expr: &str) -> Value {
    let src = format!("vela! 0.9; {code} svg! data-test=$(JSON.stringify({expr}));");
    let mut vm = Execution::new(Options::default());
    vm.compile(Output::SVG, &src).unwrap();
    serde_json::from_str(&vm.document.nodes[0].attrs["data-test"]).unwrap()
}

fn reject(source: &str) -> String {
    let src = format!("vela! 0.9; {source} svg!;");
    Execution::new(Options::default())
        .compile(Output::SVG, &src)
        .unwrap_err()
        .code
}

#[test]
fn work_duration_is_bound_once_and_does_not_change_the_observation_time() {
    for text in ["1.5", "1.5s", "1500ms", "$duration", "$(duration*2/2)"] {
        let src = format!(
            r#"vela! 0.9; params!(duration:ℝ[1,2]=1);
            duration! {text}; svg! "0 0 10 10" {{circle! $time 4 2;}}"#
        );
        for formatted in [
            format_source(&src, false).unwrap(),
            format_source(&src, true).unwrap(),
        ] {
            let mut opts = Options::default();
            opts.params.insert("duration".into(), 1.5);
            let mut vm = Execution::new(opts);
            let program = vm.compile(Output::scene(Time(0, 1)), &formatted).unwrap();
            assert_eq!(vm.duration, Some(1.5));
            let snapshot = program
                .instantiate(Time(3, 1), &mut Stats::default())
                .unwrap();
            assert!(output::svg(&snapshot).unwrap().contains("cx=\"3\""));
        }
    }
    for src in [
        "duration! 1; duration! 1;",
        "duration! 0;",
        "duration! -1ms;",
        "duration! 2min;",
        "duration! $(1/0);",
        "duration! dur=1s;",
        "duration!;",
        "duration! 1s 2s;",
        "duration! 1s {}",
        "svg! { duration! 2; }",
        "if(true){duration! 1;}",
    ] {
        assert_eq!(reject(src), "E_DURATION", "{src}");
    }
    assert_eq!(reject("duration! $(time+1);"), "E_STAGE");
}

#[test]
fn packaged_programs_validate_literal_lengths_before_binding() {
    for length in ["0s", "-10ms", "2min"] {
        let src = format!("vela! 0.9; duration! {length}; svg!;");
        let err = Execution::new(Options::default())
            .compile(Output::PROGRAM, &src)
            .unwrap_err();
        assert_eq!(err.code, "E_DURATION", "{length}");
    }
}

#[test]
fn clock_boundaries_use_decimal_time_and_include_only_the_start() {
    let code = r#"
      function read(t,looping) {
        const m=timeline(t,{begin:100ms,duration:200ms,loop:looping});
        return [m.time,m.progress,m.iteration,m.active];
      }
    "#;
    assert_eq!(value(code,"[read(0,true),read(.1,false),read(.2,false),read(.3,false),read(.3,true),read(.75,true)]"),
        json!([[0,0,0,false],[0,0,0,true],[0.1,0.5,0,true],[0.2,1,0,false],[0,0,1,true],[0.05,0.25,3,true]]));
    assert_eq!(
        value(
            "const a=timeline(1,{begin:-1,duration:4});",
            "timeline(a.time,4).progress"
        ),
        json!(0.5)
    );
    assert_eq!(
        reject("const a=timeline(1,2); const alias=a; alias.time=0;"),
        "E_READONLY"
    );
    for bad in [
        "timeline(1,0)",
        "timeline(1,{duration:2,loop:1})",
        "timeline(0,{dur:2})",
        "timeline(1/0,1)",
    ] {
        assert!(matches!(
            reject(&format!("const v={bad};")).as_str(),
            "E_TYPE" | "E_TIMELINE"
        ));
    }
}

#[test]
fn keys_hold_endpoints_cut_at_duplicate_times_and_apply_easing_per_segment() {
    let keys = "const keys=[[1,0],[2,10],[2,20],[4,40]];";
    assert_eq!(
        value(keys, "[0,1,1.5,2,3,4,10].map(t=>keyframes(t,keys))"),
        json!([0, 0, 5, 20, 30, 40, 40])
    );
    assert_eq!(
        value(
            keys,
            r#"[keyframes(3,keys,{easing:u=>u*u}),keyframes(1.5,keys,{mode:"discrete"}),keyframes(0,[[1,8]])]"#
        ),
        json!([25, 0, 8])
    );
    assert_eq!(
        value(
            keys,
            r#"["linear","ease-in","ease-out","ease-in-out",[0,0,1,1]].map(k=>Math.round(keyframes(1.5,keys,{easing:k})*10))"#
        ),
        json!([50, 32, 68, 50, 50])
    );
    assert_eq!(
        value(
            "",
            r#"[keyframes(.5,[[0,true],[1,false]]),keyframes(.5,[[0,"on"],[1,"off"]]),keyframes(1,[[0,[3,-1]],[2,[5,3]]])]"#
        ),
        json!([true, "on", [4, 1]])
    );
    for bad in [
        "[]",
        "[[2,2],[1,4]]",
        "[[1/0,2]]",
        "[[2]]",
        "[[0,0],[1,1]],{mode:'discrete',easing:'linear'}",
        "[[0,0],[1,1]],{easing:[-1,0,1,1]}",
        "[[0,0],[1,1]],{easing:t=>1-t}",
    ] {
        assert_eq!(
            reject(&format!("const x=keyframes(.5,{bad});")),
            "E_TYPE",
            "{bad}"
        );
    }
}

#[test]
fn colors_are_premultiplied_and_paths_preserve_commands_and_arc_flags() {
    assert_eq!(
        value("", r##"keyframes(.5,[[0,"#ff000000"],[1,"blue"]])"##),
        json!("#0000ff80")
    );
    assert_eq!(
        value("", r#"keyframes(.5,[[0,"M1"],[1,"M2"]])"#),
        json!("M1")
    );
    let code = r#"
        const a=new Path2D("M0 0A1 3 0 0 1 10 8z");
        const b=new Path2D("M2 4A3 5 90 0 1 18 6z");
        const c=new Path2D("M2 4A3 5 90 1 1 18 6z");
    "#;
    assert_eq!(
        value(code, "keyframes(.5,[[0,a],[1,b]]).getPathData()[1].values"),
        json!([2, 4, 45, 0, 1, 14, 7])
    );
    assert_eq!(value(code, "keyframes(.5,[[0,a],[1,c]])===a"), json!(true));
    assert_eq!(
        value("", r#"keyframes(.5,[[0,"M0 1L2 3"],[1,"M2 3L4 5"]])"#),
        json!("M1 2 L3 4")
    );
}

#[test]
fn transforms_compose_right_to_left_and_native_time_supports_random_access() {
    assert_eq!(
        value("", "(translate(10,20)*rotate(90)*scale(2,3))*[1,2]"),
        json!([4, 22])
    );
    assert_eq!(value("", "rotate(90,3,2)*[3,2]"), json!([3, 2]));
    for bad in ["translate()", "rotate(1,2)", "scale(1,2,3)", "rotate(1/0)"] {
        assert_eq!(reject(&format!("const v={bad};")), "E_TYPE");
    }
    let src = r#"vela! 0.9; duration! 2s;
        const loop=timeline(time,{duration:1,loop:true});
        const x=keyframes(loop.progress,[[0,0],[1,16]],{easing:t=>t*t});
        svg! "0 0 16 2" {rect! 0 0 2 2 fill=red transform=$(translate(x,0)*scale(1));}"#;
    let mut vm = Execution::new(Options::default());
    let prog = vm.compile(Output::scene(Time(0, 1)), src).unwrap();
    for (t, x) in [
        (Time(1, 2), 4),
        (Time(0, 1), 0),
        (Time(3, 2), 4),
        (Time(1, 1), 0),
    ] {
        let (_, f) = prog.frame(t, None, None, &mut Stats::default()).unwrap();
        assert_eq!(&f.pixels[4 * x..4 * x + 4], &[255, 0, 0, 255]);
    }
}

#[test]
fn visual_attributes_are_current_values_and_sounds_take_a_duration() {
    for tag in [
        "animate",
        "animateTransform",
        "animateMotion",
        "animateColor",
        "set",
        "mpath",
        "discard",
        "s:animate",
    ] {
        let src = format!("if (false) {{svg! {{{tag}!;}}}}");
        assert_eq!(reject(&src), "E_UNSUPPORTED", "{src}");
    }
    for src in ["!timeline duration=4s;", "!timeline dur=4s {svg!;}"] {
        assert_eq!(reject(src), "E_PARSE", "{src}");
    }
    for (src, code) in [
        ("svg! {g! transform=$(t=>rotate(t));}", "E_SVG_VALUE"),
        ("svg! {sound! $(toPCM([0,1],t=>0));}", "E_AUDIO_TIME"),
    ] {
        let mut vm = Execution::new(Options::default());
        let e = vm
            .compile(
                Output::SVG,
                &format!("vela! 0.9; import {{pcm as toPCM}} from \"std:audio\"; {src}"),
            )
            .unwrap_err();
        assert_eq!(e.code, code, "{src}");
    }
}

#[test]
fn orbit_and_transform_use_the_same_observation_seconds_as_svg() {
    let src = r#"vela! 0.9;
        import * as d from "std:3d";
        duration! 2s;
        svg! "0 0 100 100" {
            const c={eye:[0,0,10],mode:"ortho",fx:10,fy:10,cx:50,cy:50,orbit:time*90};
            d.scene! camera=$c {
                d.group! options=$({transform:"translate("+time+" 0 0)"}) {
                    d.line! $({x1:1,y1:-1,z1:0,x2:1,y2:1,z2:0,stroke:"red"});
                }
            }
            const p=d.project(c,[1+time,0,0]);
            circle! $p[0] $p[1] 2 fill=blue;
        }"#;
    let mut vm = Execution::new(Options::default());
    let program = vm.compile(Output::scene(Time(0, 1)), src).unwrap();
    for (t, x) in [
        (Time(1, 1), 50),
        (Time(0, 1), 60),
        (Time(2, 1), 20),
        (Time(1, 1), 50),
    ] {
        let snapshot = program.instantiate(t, &mut Stats::default()).unwrap();
        let svg = output::svg(&snapshot).unwrap();
        assert!(svg.contains(&format!(r#"M{x} 60L{x} 40"#)), "{svg}");
        assert!(svg.contains(&format!(r#"cx="{x}""#)), "{svg}");
        assert!(!svg.contains("<animate"));
    }
}

fn verify_motion(body: &str, assertions: &str) -> Result<(), vela_core::Error> {
    let src = format!(
        r#"vela! 0.9; duration! 2s;
        svg! "0 0 100 100" width=100 height=100 {{ {body} }}
        verify! artifact {{ {assertions} }}"#
    );
    let mut vm = Execution::new(Options {
        check: true,
        strict_verification: true,
        ..Options::default()
    });
    let bytes = vm.compile(Output::SVG, &src)?;
    let svg = String::from_utf8(bytes).unwrap();
    assert!(
        svg.contains("fill=\"freeze\"") && !svg.contains("repeatCount="),
        "{svg}"
    );
    Ok(())
}

#[test]
fn frozen_motion_verifies_both_sides_of_the_end_and_interval_bounds() {
    let body = "circle! $(keyframes(time,[[0,0],[1,10]])) 5 1 id=p;";
    verify_motion(
        body,
        r#"
        @p(.5).center=[5,5];
        @p(1).center=[10,5];
        @p(2).center=[10,5];
        @p′(1⁻).center=[10,0];
        @p′(1).center=[0,0];
        @p′(2⁻).center=[0,0];
        @p′(1)=@p′(2⁻);
        ∀ t ∈ [0,1), ‖@p′.center‖ = 10;
        ∀ t ∈ [0,1), ‖@p.center-[0,5]‖ < 10;
        ∀ t ∈ [1,3], ‖@p.center-[10,5]‖ ≤ 0;
    "#,
    )
    .unwrap();
    for claim in [
        "@p(1).center=[0,5];",
        "@p′(1).center=[10,0];",
        "∀ t ∈ [0,1], ‖@p′.center‖ = 10;",
        "∀ t ∈ [0,1], ‖@p.center-[0,5]‖ < 10;",
    ] {
        assert_eq!(
            verify_motion(body, claim).unwrap_err().code,
            "E_VERIFY",
            "{claim}"
        );
    }
}

#[test]
fn delayed_motion_and_relative_anchors_do_not_wrap() {
    verify_motion(
        "circle! $(keyframes(time,[[1,3],[2,13]])) 0 1 id=p;",
        "@p′(1⁻).x=0; @p′(1).x=10; @p(2).x=13; @p′(2⁻).x=10; @p′(2).x=0; @p(4).x=13;",
    )
    .unwrap();
    verify_motion(
        "line! $(keyframes(time,[[0,0],[1,10]])) 0 12 0 id=l;
         g! id=a transform=$(rotate(90*time)) {circle! 1 0 1;}",
        "∀ t ∈ [1,3], @l.start=[10,0]; svg.point(\"a\",2,1,0)=vector(-1,0); svg.point(\"a\",3,1,0)=vector(-1,0);",
    ).unwrap();
}
