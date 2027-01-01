//! An editable snapshot must never substitute for a numeric observation.
use std::sync::Arc;
use vela_core::{
    scene::{Bindings, CancelToken, FrameSpec, SceneProgram, Stats, Time},
    session::{Config, Engine, Files, ObjectQuery, Patch, Product, Query},
    Execution, Options, Output,
};

const STAR: &str = include_str!("../../../examples/astrolabe.vela");
const MOTION: &str = r#"vela! 0.9; svg! "0 0 32 32" {
    title! {|Moving|}
    g! transform=$(rotate(time*3)) opacity=$(1-time/10) {
        circle! $(6+time) 8 4 fill=red id=dot;
    }
}"#;

fn bind(source: &str, at: Time) -> SceneProgram {
    Execution::new(Options::default())
        .compile(Output::scene(at).preserve_svg(), source)
        .unwrap()
}

#[test]
fn editable_poses_prefer_retained_transforms_then_checked_svg() {
    for (source, retained) in [(STAR, true), (MOTION, false)] {
        let p = bind(source, Time::default());
        for t in [3, 1, 3] {
            let at = Time(t, 1);
            let mut stats = Stats::default();
            let actual = p.svg(at, &mut stats).unwrap();
            let cold = bind(source, at);
            if retained {
                assert_eq!(stats.0["retimed_transforms"], 3);
                assert!(!stats.0.contains_key("svg_scene_skips"));
            } else {
                assert_eq!(stats.0["svg_scene_skips"], 1);
                assert!(!stats.0.contains_key("retimed_transforms"));
            }
            assert!(!stats.0.contains_key("numeric_scene_builds"));
            assert!(actual == cold.svg(at, &mut Stats::default()).unwrap());
            let mut numeric = Stats::default();
            let s = p.instantiate(at, &mut numeric).unwrap();
            if retained {
                assert_eq!(numeric.0["retimed_transforms"], 3);
                assert!(!numeric.0.contains_key("numeric_scene_builds"));
            } else {
                assert_eq!(numeric.0["numeric_scene_builds"], 1);
            }
            assert!(s == cold.instantiate(at, &mut Stats::default()).unwrap());
            for roi in [None, Some([1, 3, 19, 17])] {
                let frame = |p: &SceneProgram| {
                    p.frame(at, Some([64, 64]), roi, &mut Stats::default())
                        .unwrap()
                        .1
                };
                assert!(frame(&p) == frame(&cold));
            }
        }
    }
}

#[test]
fn session_keeps_vector_snapshots_out_of_numeric_consumers() {
    let retained = MOTION
        .replace("$(6+time)", "9")
        .replace("$(1-time/10)", ".7");
    check_session(&retained, "retimed_transforms");
    check_session(MOTION, "svg_scene_skips");
}

fn check_session(source: &str, counter: &str) {
    let e = Engine::new(Config {
        workers: 2,
        ..Default::default()
    });
    let rev = e
        .open(
            "main.vela",
            Files::from([("main.vela".into(), Arc::from(source))]),
        )
        .unwrap();
    let run = |q| {
        e.evaluate(&rev, &Bindings::new(), q, &CancelToken::default())
            .unwrap()
    };
    let at = Time(3, 1);
    let cold = bind(source, at);
    let svg = |t| {
        let r = run(Query::Svg(t));
        let Product::Svg(bytes) = r.product else {
            panic!()
        };
        (bytes, r.stats)
    };
    let (_, initial) = svg(Time::default());
    assert_eq!(initial.0["numeric_scene_builds"], 1);
    let cancel = CancelToken::default();
    cancel.cancel();
    assert_eq!(
        e.evaluate(&rev, &Bindings::new(), Query::Svg(at), &cancel)
            .unwrap_err()
            .code,
        "E_CANCELLED"
    );
    let (bytes, stats) = svg(at);
    assert_eq!(stats.0[counter], 1);
    assert_eq!(bytes.as_ref(), cold.svg(at, &mut Stats::default()).unwrap());
    let spec = FrameSpec {
        at,
        viewport_px: [32, 32],
        roi_px: Some([3, 2, 13, 14]),
    };
    let Product::Object(info) = run(Query::Object(
        at,
        ObjectQuery {
            id: "dot".into(),
            expect: None,
        },
    ))
    .product
    else {
        panic!()
    };
    let scene = cold.instantiate(at, &mut Stats::default()).unwrap();
    assert_eq!(
        info["object"],
        scene.object("dot", &CancelToken::default()).unwrap()
    );
    let Product::Frame(frame) = run(Query::Frame(spec.clone())).product else {
        panic!()
    };
    assert_eq!(
        frame,
        cold.frame(at, None, spec.roi_px, &mut Stats::default())
            .unwrap()
            .1
    );
    let Product::Inspect(hit) = run(Query::Inspect(spec.clone())).product else {
        panic!()
    };
    assert!(hit.iter().any(|c| c.id.as_deref() == Some("dot")));
    assert!(matches!(
        run(Query::Png(spec.clone())).product,
        Product::Png(_)
    ));
    assert!(matches!(
        run(Query::Verify { spec, rgba: [0; 4] }).product,
        Product::Verified(Some(_))
    ));
    let changed = source.replace("red", "blue");
    let edit = e
        .revise(&rev, vec![Patch::replace("main.vela", &changed)])
        .unwrap();
    let edited = e
        .evaluate(
            &edit,
            &Bindings::new(),
            Query::Svg(at),
            &CancelToken::default(),
        )
        .unwrap();
    let Product::Svg(new) = edited.product else {
        panic!()
    };
    assert_ne!(new, bytes);
    assert_eq!(
        new.as_ref(),
        bind(&changed, at).svg(at, &mut Stats::default()).unwrap()
    );
    assert_eq!(svg(at).0, bytes);
}

#[test]
fn malformed_replays_keep_the_first_numeric_error_and_origin() {
    for body in [
        r#"circle! 4 4 $(3-time);"#,
        r#"rect! 0 0 $(3-time) 2;"#,
        r#"ellipse! 1 2 4 $(3-time);"#,
        r#"circle! $(time?1e308:0) 1 $(time?1e308:1);"#,
        r#"path! $(time ? "M0 X" : "M0 0L2 3");"#,
        r#"g! transform=$(time ? "wrong" : "translate(0 0)") { circle! 1 2 3; }"#,
        r##"use! $(time ? "#missing" : "#ok"); defs! {circle! 0 0 1 id=ok;}"##,
        r#"circle! 4 4 2 stroke=red stroke-width=$(1-time); circle! 5 5 $(3-time);"#,
    ] {
        let source = format!(r#"vela! 0.9; svg! "0 0 32 32" {{ title! {{|海|}} {body} }}"#);
        let p = bind(&source, Time::default());
        let at = Time(4, 1);
        let a = p.svg(at, &mut Stats::default()).expect_err(body);
        let b = p.instantiate(at, &mut Stats::default()).expect_err(body);
        assert_eq!(a, b, "{body}");
        assert!(p.svg(Time::default(), &mut Stats::default()).is_ok());
    }
}

#[test]
fn delivery_contracts_and_resource_changes_still_lower() {
    for src in [
        format!("{MOTION} verify! {{ 1=1; }}"),
        MOTION.replace("fill=red", r#"fill=$(time ? "blue" : "red")"#),
        MOTION.replace("title! {|Moving|}", "if(time){rect! 1 1 2 2;}"),
        MOTION
            .replace(
                "title! {|Moving|}",
                "defs! {radialGradient! id=glow {stop! 0 red; stop! 1 blue;}}",
            )
            .replace("fill=red", r#"fill="url(#glow)""#),
    ] {
        let p = bind(&src, Time::default());
        let mut stats = Stats::default();
        let at = Time(2, 1);
        let b = p.svg(at, &mut stats).unwrap();
        assert_eq!(b, bind(&src, at).svg(at, &mut Stats::default()).unwrap());
        assert_eq!(stats.0.get("numeric_scene_builds"), Some(&1), "{src}");
    }
}

#[test]
fn snapshot_limits_are_checked_after_substitution() {
    let src = r#"vela! 0.9; svg! "0 0 32 32" { title! {|Budget|} g! transform=$(rotate(time)){circle! 3 4 2;} }"#;
    let zero = Time::default();
    let len = bind(src, zero)
        .svg(zero, &mut Stats::default())
        .unwrap()
        .len();
    let mut opts = Options::default();
    opts.limits.output = len;
    let p = Execution::new(opts)
        .compile(Output::scene(zero).preserve_svg(), src)
        .unwrap();
    let at = Time(3, 1);
    let err = p.svg(at, &mut Stats::default()).unwrap_err();
    assert_eq!(err.code, "E_BUDGET");
    assert_eq!(err, p.instantiate(at, &mut Stats::default()).unwrap_err());
}

#[test]
fn concurrent_projections_keep_independent_values_and_errors() {
    let src = MOTION.replace("circle! $(6+time) 8 4", "rect! $(6+time) 8 $(4-time) 5");
    let p = bind(&src, Time::default());
    std::thread::scope(|scope| {
        for t in [1, 5, 3, 2, 1] {
            let p = &p;
            let source = &src;
            scope.spawn(move || {
                let at = Time(t, 1);
                let mut stats = Stats::default();
                let svg = p.svg(at, &mut stats);
                if t > 4 {
                    assert_eq!(
                        svg.unwrap_err(),
                        p.instantiate(at, &mut Stats::default()).unwrap_err()
                    );
                } else {
                    assert_eq!(stats.0["svg_scene_skips"], 1);
                    assert_eq!(
                        svg.unwrap(),
                        bind(source, at).svg(at, &mut Stats::default()).unwrap()
                    );
                }
            });
        }
    });
}
