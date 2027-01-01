use super::*;
use crate::Output;

const SKY: &str = include_str!("../../../../../../examples/astrolabe.vela");
const TILES: &str = r#"vela! 0.9; params!(speed:ℝ[1,20]=8);
macro tile(dx) {
    g! transform=$(translate(time*speed+dx, -time)) {
        rect! 0 0 5 5 fill=red;
    }
}
svg! "-30 -30 60 60" {
    title! {|雪 & 星|}
    tile(0);
    g! { circle! 1 2 3; }
    tile(9);
    g! transform=$(scale(1+time/2)) { circle! 0 0 4; }
}"#;

fn compare(p: &SceneProgram, at: Time, expected: u64) {
    let token = CancelToken::default();
    let mut stats = Stats::default();
    let actual = p.plan.at(at, &p.ports, &token, &mut stats, None).unwrap();
    let reference = p
        .plan
        .sample(at, None, &token, &mut Stats::default())
        .unwrap();
    assert_eq!(
        stats.0.get("retimed_transforms").copied().unwrap_or(0),
        expected,
        "{stats:?}"
    );
    assert!(actual.svg == reference.svg, "SVG mismatch at {at:?}");
    assert_eq!(actual.scene, reference.scene);
}

#[test]
fn timed_macro_instances_preserve_origins_and_vector_bytes_offline() {
    for source in [SKY, TILES] {
        let bytes = Execution::new(Options::default())
            .compile(Output::PROGRAM, source)
            .unwrap();
        for linked in [false, true] {
            let mut vm = Execution::new(Options::default());
            let program = if linked {
                vm.load_program(std::str::from_utf8(&bytes).unwrap())
                    .unwrap()
            } else {
                vm.prepare(source).unwrap()
            };
            let p = vm
                .run_program(Output::scene(Time(1, 4)).preserve_svg(), &program)
                .unwrap();
            for t in [
                Time(24, 1),
                Time(1, 4),
                Time(0, 1),
                Time(301, 53),
                Time(23_999, 1000),
                Time(29, 3),
                Time(-1, 8),
                Time(1, u64::MAX),
                Time(i64::MAX, 1),
            ] {
                compare(&p, t, if t == Time(1, 4) { 0 } else { 3 });
            }
        }
    }
}

fn compile(source: &str, options: Options) -> SceneProgram {
    Execution::new(options)
        .compile(Output::scene(Time::default()).preserve_svg(), source)
        .unwrap()
}

#[test]
fn captures_and_scene_storage_are_private_to_a_binding() {
    let program = Execution::new(Options::default()).prepare(TILES).unwrap();
    let bind = |speed| {
        let mut vm = Execution::new(Options::default());
        vm.options.params.insert("speed".into(), speed);
        vm.run_program(Output::scene(Time::default()), &program)
            .unwrap()
    };
    let slow = bind(2.);
    let fast = bind(16.);
    let at = Time(9, 7);
    let first = slow.instantiate(at, &mut Stats::default()).unwrap();
    assert_ne!(first, fast.instantiate(at, &mut Stats::default()).unwrap());
    assert_eq!(first, slow.instantiate(at, &mut Stats::default()).unwrap());
    for p in [&slow, &fast] {
        compare(p, at, 3);
    }
    fn contents(s: &Scene) -> &Arc<[Node]> {
        let NodeKind::Group(root) = &s.nodes[0].kind else {
            panic!()
        };
        let NodeKind::Group(tile) = &root[0].kind else {
            panic!()
        };
        tile
    }
    assert!(Arc::ptr_eq(
        contents(&first),
        contents(&slow.plan.retained().scene)
    ));
    let edited = compile(&TILES.replace("fill=red", "fill=blue"), Options::default());
    compare(&edited, at, 3);
    let bytes = edited.svg(at, &mut Stats::default()).unwrap();
    assert!(std::str::from_utf8(&bytes).unwrap().contains("blue"));
}

#[test]
fn no_partial_plan_for_indirect_reads_effects_or_shared_transforms() {
    for change in [
        "if(time>1) { circle! 0 0 2; }",
        "const f=()=>time; circle! $(f()) 0 2;",
        "const alias=time; g! transform=$(rotate(alias));",
        "g! { g! transform=$(rotate(time)); }",
        "g! transform=$(rotate(time)) id=a; use! #a;",
        "g! transform=$(rotate(time)) { const m=getCTM(); }",
        "g! transform=$(rotate(time)) { const lookup=getLocalMatrix; }",
        "g! transform=$(rotate(time>2?0:time));",
        "circle! $(viewport.width) 2 3;",
        "circle! $(state.x??2) 2 3;",
        "circle! $(Math.random()) 2 3;",
        "sound! $(toPCM('1ms',s=>0.1));",
        "const r=a=>rotate(a); g! transform=$(r(time));",
        "g! ...$({transform:rotate(time)}) transform=$(rotate(3));",
    ] {
        let mut source = TILES.replace("tile(9);", change);
        if change.contains("toPCM") {
            source = source.replace(
                "vela! 0.9;",
                "vela! 0.9; import {pcm as toPCM} from \"std:audio\";",
            );
        }
        let p = compile(
            &source,
            Options {
                seed: Some(8),
                ..Options::default()
            },
        );
        assert!(p.plan.retime.is_none(), "{change}");
        compare(&p, Time(3, 1), 0);
    }
    let checked = format!("{TILES} verify! {{speed>0;}}");
    assert!(compile(&checked, Options::default()).plan.retime.is_none());
    for options in [
        Options {
            observe: true,
            ..Options::default()
        },
        Options {
            numeric: false,
            ..Options::default()
        },
        Options {
            strict_svg: true,
            ..Options::default()
        },
        Options {
            strict_verification: true,
            ..Options::default()
        },
    ] {
        let p = compile(TILES, options);
        assert!(p.plan.retime.is_none());
    }
}

fn failure(p: &SceneProgram, at: Time) -> Error {
    let mut stats = Stats::default();
    let error = p.svg(at, &mut stats).unwrap_err();
    let expected = p
        .plan
        .sample(at, None, &CancelToken::default(), &mut Stats::default())
        .err()
        .unwrap();
    assert_eq!(
        (&error.code, &error.message, error.origin),
        (&expected.code, &expected.message, expected.origin)
    );
    assert!(!stats.0.contains_key("retimed_transforms"));
    error
}

#[test]
fn failed_matrix_replays_at_original_position_and_cancellation_never_publishes() {
    let source = TILES.replace("time*speed", "speed/(1-time)");
    let p = compile(&source, Options::default());
    compare(&p, Time(1, 2), 3);
    let error = failure(&p, Time(1, 1));
    assert!(error.origin >= source.find("translate").unwrap());
    assert_eq!(
        p.svg(Time(1, 0), &mut Stats::default()).unwrap_err().code,
        "E_TIME"
    );
    let polls = std::sync::atomic::AtomicUsize::new(0);
    let token =
        CancelToken::new(move || polls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) > 1);
    let mut stats = Stats::default();
    let e = p
        .plan
        .at(Time(7, 1), &p.ports, &token, &mut stats, None)
        .err()
        .unwrap();
    assert_eq!(e.code, "E_CANCELLED");
    assert!(stats.0.is_empty());
    compare(&p, Time(2, 1), 3);
}

#[test]
fn linked_module_keeps_the_import_site_and_library_diagnostic() {
    let source = r#"vela! 0.9; import {tile} from "./m.vela";
    svg! "-8 -8 16 16" { tile(time); tile(time*2); }"#;
    let module =
        "vela! 0.9; export macro tile(x) { g! transform=$(rotate(1/(x-1))) {circle! 1 2 3;} }";
    let mut vm = Execution::new(Options {
        modules: [("m.vela".to_owned(), module.to_owned())].into(),
        ..Options::default()
    });
    let bytes = vm.compile(Output::PROGRAM, source).unwrap();
    let mut reader = Execution::new(Options::default());
    let offline = reader
        .load_program(std::str::from_utf8(&bytes).unwrap())
        .unwrap();
    let p = reader
        .run_program(Output::scene(Time::default()).preserve_svg(), &offline)
        .unwrap();
    assert!(p.plan.retime.is_none());
    compare(&p, Time(9, 5), 0);
    let error = failure(&p, Time(1, 2));
    assert!(error.message.contains("m.vela:1:"), "{error}");
    assert!(error.origin < source.find("svg").unwrap());
}

#[test]
fn validation_debits_and_limits_follow_decimal_lengths() {
    for source in [SKY, TILES] {
        let p = compile(source, Options::default());
        let plan = p.plan.retime.as_ref().unwrap();
        for at in [Time(0, 1), Time(43, 37)] {
            let mut vm = Execution::new(Options::default());
            vm.run_program(Output::scene(at).preserve_svg(), &p.plan.program)
                .unwrap();
            let mut total = (plan.steps, plan.allocated, plan.output);
            for slot in &plan.slots {
                let text = &vm.document.nodes[0].children[slot.xml].attrs["transform"];
                let (steps, bytes) = svg::validation_cost(slot.other_chars + text.len());
                total.0 += steps;
                total.1 += bytes;
                total.2 += text.len();
            }
            assert_eq!(
                total,
                (vm.budget.steps, vm.budget.allocated, vm.budget.output_bytes)
            );
        }
    }
    let mut vm = Execution::new(Options::default());
    vm.compile(Output::scene(Time::default()).preserve_svg(), SKY)
        .unwrap();
    for key in [
        "steps",
        "allocation",
        "output",
        "depth",
        "nodes",
        "array",
        "string",
    ] {
        let mut options = Options::default();
        let bound = match key {
            "output" => vm.budget.output_bytes,
            "steps" => vm.budget.steps,
            "allocation" => vm.budget.allocated,
            _ => options.limits.get(key).unwrap() - 1,
        };
        options.limits.set(key, bound);
        let p = compile(SKY, options);
        assert!(p.plan.retime.is_none());
        if matches!(key, "output" | "steps" | "allocation") {
            assert_eq!(failure(&p, Time(1, 8)).code, "E_BUDGET");
        }
    }
}

#[test]
fn resident_queries_rebind_after_edits_and_parameter_changes() {
    use crate::session::{Engine, Files, Patch, Product, Query};
    let engine = Engine::default();
    let old = engine
        .open(
            "test.vela",
            Files::from([("test.vela".into(), Arc::from(TILES))]),
        )
        .unwrap();
    let edited = TILES.replace("tile(9)", "tile(12)");
    let new = engine
        .revise(&old, vec![Patch::replace("test.vela", edited.clone())])
        .unwrap();
    for (revision, src, speed) in [(&old, TILES, 2.), (&new, &edited, 2.), (&old, TILES, 11.)] {
        let params = Bindings::from([("speed".into(), speed)]);
        let reference = compile(
            src,
            Options {
                numeric: false,
                params: params.clone(),
                ..Default::default()
            },
        );
        for t in [Time(3, 2), Time(1, 7), Time(0, 1)] {
            let response = engine
                .evaluate(revision, &params, Query::Svg(t), &CancelToken::default())
                .unwrap();
            let Product::Svg(bytes) = response.product else {
                panic!()
            };
            assert_eq!(
                bytes.as_ref(),
                reference.svg(t, &mut Stats::default()).unwrap()
            );
            if t == Time(1, 7) {
                assert_eq!(response.stats.0.get("retimed_transforms"), Some(&3));
            }
        }
    }
}
