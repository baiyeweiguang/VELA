//! Public entry-point tests. Every variant starts with canonical VELA.
use std::sync::Arc;
use vela_core::{
    scene::{Bindings, CancelToken, Frame, FrameSpec, Stats, Time},
    session::{Engine, Files, Patch, Product, Query},
    Execution, Limits, Options, Output,
};

fn sample(source: &str, opts: Options) -> (Frame, Stats) {
    let mut vm = Execution::new(opts);
    let mut stats = Stats::default();
    let output = vm.compile(Output::scene(Time::default()), source).unwrap();
    let (_, frame) = output
        .frame(Time::default(), None, None, &mut stats)
        .unwrap();
    (frame, stats)
}

#[test]
fn numeric_observations_deopt_without_changing_javascript_values() {
    let code = r#"vela! 0.9; params!(n:ℤ[-1,1]=0); svg! "0 0 10 1" {
      for(let i=n;i<1;i++){rect! $(Math.atan2(i,-1)+4) 0 1 1;}
    }"#;
    let mut options = Options::default();
    options.params.insert("n".into(), -0.0);
    let (negative, stats) = sample(code, options.clone());
    assert_eq!(stats.0.get("numeric_deopts"), Some(&1));
    assert_eq!(
        negative,
        sample(
            code,
            Options {
                numeric: false,
                ..options.clone()
            }
        )
        .0
    );
    options.params.insert("n".into(), 0.0);
    assert_ne!(negative, sample(code, options).0);
    let conditional = r#"vela! 0.9; svg! "0 0 10 1" {rect! $(1/0>1?2:7) 0 1 1;}"#;
    let (frame, stats) = sample(conditional, Options::default());
    assert_eq!(stats.0.get("numeric_deopts"), Some(&1));
    assert_eq!(
        frame,
        sample(
            conditional,
            Options {
                numeric: false,
                ..Default::default()
            }
        )
        .0
    );
}

#[test]
fn visual_budgets_and_parameter_contracts_are_target_independent() {
    let src = r#"vela! 0.9; params!(w:ℕ[1,8]=4); svg! {rect! 0 0 $w 4 fill=red;}"#;
    let check = |options: Options| {
        let doc = Execution::new(options.clone())
            .compile(Output::SVG, src)
            .unwrap_err();
        let native = Execution::new(options)
            .compile(Output::scene(Time::default()), src)
            .err()
            .unwrap();
        assert_eq!((doc.code, doc.at), (native.code, native.at));
    };
    for limits in [
        Limits {
            nodes: 1,
            ..Default::default()
        },
        Limits {
            string: 1,
            ..Default::default()
        },
        Limits {
            steps: 2,
            ..Default::default()
        },
        Limits {
            output: 1,
            ..Default::default()
        },
    ] {
        check(Options {
            limits,
            ..Default::default()
        });
    }
    check(Options {
        params: Bindings::from([("w".into(), 9.)]),
        ..Default::default()
    });
}

#[test]
fn unrelated_edits_share_work_but_import_edits_update_and_revalidate() {
    let engine = Engine::default();
    let source = r#"vela! 0.9; import {mark} from "./mark.vela"; svg! "0 0 1 1" {mark();}"#;
    let imported = "vela! 0.9; export macro mark(){rect! 0 0 1 1 fill=red;}";
    let files = Files::from([
        ("main.vela".into(), Arc::from(source)),
        ("mark.vela".into(), Arc::from(imported)),
    ]);
    let root = engine.open("main.vela", files).unwrap();
    let q = Query::Frame(FrameSpec {
        at: Time::default(),
        viewport_px: [1, 1],
        roi_px: None,
    });
    let render = |r| {
        engine
            .evaluate(r, &Bindings::new(), q.clone(), &CancelToken::default())
            .unwrap()
    };
    let a = render(&root);
    let unused = engine
        .revise(&root, vec![Patch::replace("scratch.vela", "in progress")])
        .unwrap();
    assert_eq!(unused.compile_stats().0["frontend_dependency_hits"], 1);
    let b = render(&unused);
    assert_eq!(b.stats.0["product_hits"], 1);
    assert_ne!(a.input_sha256, b.input_sha256);
    let edit = engine
        .revise(
            &unused,
            vec![Patch::replace("mark.vela", imported.replace("red", "blue"))],
        )
        .unwrap();
    assert_eq!(edit.compile_stats().0["frontend_unit_hits"], 1);
    let Product::Frame(blue) = render(&edit).product else {
        panic!()
    };
    assert_eq!(blue.pixels.as_ref(), [0, 0, 255, 255]);
    let Product::Frame(old) = render(&root).product else {
        panic!()
    };
    assert_eq!(old.pixels.as_ref(), [255, 0, 0, 255]);
    let bad = engine.revise(
        &edit,
        vec![Patch::replace(
            "mark.vela",
            imported.replace("mark", "other"),
        )],
    );
    assert_eq!(bad.unwrap_err().code, "E_EXPORT");
}

#[test]
fn random_draws_replay_within_a_run_and_refresh_between_runs() {
    let src = r#"vela! 0.9; svg! "0 0 32 32"{circle! $(Math.random()*16) 12 4;}"#;
    let mut vm = Execution::new(Options::default());
    let program = vm.prepare(src).unwrap();
    let doc = vm.run_program(Output::SVG, &program).unwrap();
    let seed = vm.random.seed.unwrap();
    assert!(seed < 1 << 53);
    let mut replay = Execution::new(Options::default());
    replay
        .run_program(Output::scene(Time::default()), &program)
        .unwrap();
    assert_eq!(replay.random.seed, Some(seed));
    let mut fresh = Execution::new(Options::default());
    fresh.compile(Output::SVG, src).unwrap();
    assert_ne!(fresh.random.seed, Some(seed));
    let seeded = |value| {
        let mut vm = Execution::new(Options {
            seed: Some(value),
            ..Default::default()
        });
        let out = vm.compile(Output::SVG, src).unwrap();
        assert_eq!(vm.random.seed, Some(value));
        out
    };
    assert_eq!(doc, seeded(seed));
    assert_eq!(seeded(0), seeded(0));
}
