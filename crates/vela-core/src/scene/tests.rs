use super::*;
use crate::session::{Engine, Product, Query};

fn render(source: &str, t: Time) -> Frame {
    let mut vm = Execution::new(Options::default());
    let p = vm
        .compile(crate::Output::scene(Time::default()), source)
        .unwrap();
    let mut stats = Stats::default();
    p.frame(t, Some([64, 64]), None, &mut stats).unwrap().1
}
#[test]
fn exact_period_boundary_and_frozen_end() {
    let s = r#"vela! 0.9; raw-svg! """<svg viewBox="0 0 64 64">
      <rect width="16" height="64" fill="red">
        <animate attributeName="x" from="16" to="48" dur="100ms" repeatCount="indefinite"/>
      </rect>
    </svg>""";"#;
    let t = Time(3, 10);
    let start = render(s, Time(0, 1));
    assert_eq!(render(s, t), start);
    assert_ne!(render(s, Time(299, 1000)), start);
    let finite = s.replace("indefinite", "3");
    assert_eq!(render(&finite, t).pixels[0], 255);
    assert_eq!(
        render(
            &finite.replace(r#"repeatCount="3""#, r#"repeatCount="3" fill="freeze""#),
            t
        )
        .pixels[48 * 4],
        255
    );
}
#[test]
fn native_observations_keep_explicit_random_resets() {
    let src = r#"vela! 0.8; seed! 123;
    svg! "0 0 64 64"{
        rect! $(Math.random()*32) 0 4 32 fill=red;
        seed!;
        rect! $(Math.random()*32) 32 4 32 fill=red;
    }"#;
    let frame = render(src, Time::default());
    assert_eq!(&frame.pixels[..32 * 64 * 4], &frame.pixels[32 * 64 * 4..]);
}
#[test]
fn inspect_requires_no_svg_and_closes_over_input_files() {
    let engine = Engine::default();
    let src = "vela! 0.8; import {draw} from \"./part.vela\"; svg! \"0 0 64 64\" {draw();}";
    let mut files = Files::from([("main.vela".into(), Arc::from(src))]);
    assert_eq!(
        engine.open("main.vela", files.clone()).unwrap_err().code,
        "E_IMPORT_NOT_FOUND"
    );
    files.insert(
        "part.vela".into(),
        Arc::from("vela! 0.8; export macro draw(){rect! 4 4 16 16 fill=red;}"),
    );
    let revision = engine.open("main.vela", files).unwrap();
    let response = engine
        .evaluate(
            &revision,
            &Bindings::new(),
            Query::Inspect(FrameSpec {
                at: Time::default(),
                viewport_px: [64, 64],
                roi_px: Some([5, 5, 2, 2]),
            }),
            &CancelToken::default(),
        )
        .unwrap();
    let Product::Inspect(items) = response.product else {
        panic!()
    };
    assert_eq!(items.len(), 1);
    assert!(!response.stats.0.contains_key("tile_draws"));
    assert!(!response.stats.0.contains_key("svg_serializations"));
}
#[test]
fn native_checks_and_limits_are_not_ignored() {
    let src = "vela! 0.9; svg! \"0 0 32 32\"{rect! 0 0 32 32;}";
    let low = Options {
        limits: crate::Limits {
            nodes: 0,
            ..Default::default()
        },
        ..Default::default()
    };
    assert_eq!(
        Execution::new(low.clone())
            .compile(crate::Output::SVG, src)
            .unwrap_err()
            .code,
        "E_BUDGET"
    );
    assert_eq!(
        Execution::new(low)
            .compile(crate::Output::scene(Time::default()), src)
            .err()
            .unwrap()
            .code,
        "E_BUDGET"
    );
    for src in [src, "vela! 0.8; svg!;"] {
        let mut vm = Execution::new(Options {
            baseline: Some(serde_json::json!({})),
            ..Default::default()
        });
        assert!(
            matches!(vm.compile(crate::Output::scene(Time::default()), src),Err(e) if e.code=="E_UNSUPPORTED")
        );
    }
    let mut vm = Execution::new(Options::default());
    let src = "vela! 0.8; svg! {} verify! { 2=3; }";
    assert_eq!(
        vm.compile(crate::Output::scene(Time::default()), src)
            .err()
            .unwrap()
            .code,
        "E_VERIFY"
    );
}
#[test]
fn vector_build_binds_actual_elements_and_reformatted_source() {
    let src = "vela! 0.9; // revision\nsvg! \"0 0 32 32\"{rect! 0 0 32 32;}";
    let mut vm = Execution::new(Options::default());
    let svg = vm.compile(crate::Output::SVG, src).unwrap();
    assert_eq!(
        vm.document.nodes[0].children[0].at,
        src.find("rect").unwrap()
    );
    assert_eq!(vm.manifest(&svg)["origins"][1]["line"], 2);
    for compact in [true, false] {
        let source = crate::frontend::format_source(src, compact).unwrap();
        assert_eq!(
            Execution::new(Options::default())
                .compile(crate::Output::SVG, &source)
                .unwrap(),
            svg
        );
    }
}
#[test]
fn root_transform_does_not_replace_viewbox() {
    let source = r#"vela! 0.9; svg! "0 0 16 16" width=32 height=32 transform=$(rotate(time*360)) {
        rect! 0 0 16 16 fill=red;
    }"#;
    assert_eq!(render(source, Time(1, 1)), render(source, Time(2, 1)));
}

#[test]
fn changed_macro_captures_recompute_without_replacing_the_first_pose() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let src = r#"vela! 0.9;
        const t = time % 4;
        macro draw() { g! { circle! $(8 / (2 - t)) 8 2; } }
        svg! "0 0 16 16" { draw(); }"#;
    let p = Execution::new(Options::default())
        .compile(crate::Output::scene(Time(0, 1)).preserve_svg(), src)
        .unwrap();
    let polls = AtomicUsize::new(0);
    let token = CancelToken::new(move || polls.fetch_add(1, Ordering::Relaxed) >= 10);
    assert!(p
        .plan
        .at(Time(1, 1), &p.ports, &token, &mut Stats::default(), None)
        .is_err());
    assert!(token.flagged());
    let mut stats = Stats::default();
    let start = p.svg(Time(0, 1), &mut stats).unwrap();
    for _ in 0..2 {
        let mut miss = Stats::default();
        let one = p.svg(Time(1, 1), &mut miss).unwrap();
        assert_ne!(start, one);
        assert_eq!(miss.0["static_fragment_hits"], 0);
        let error = p.svg(Time(2, 1), &mut Stats::default()).unwrap_err();
        assert_eq!(error.code, "E_SVG_VALUE");
        let mut hit = Stats::default();
        assert_eq!(start, p.svg(Time(4, 1), &mut hit).unwrap());
        assert_eq!(hit.0["static_fragment_hits"], 1);
    }
}
