//! A game host corrects two late inputs without advancing a shared clock.
use std::sync::Arc;
use vela_core::{
    scene::{timeline::History, Bindings, CancelToken, FrameSpec, Stats, Time},
    session::{Engine, Files, Product, Query},
};

#[test]
fn late_inputs_only_replay_the_suffix_and_old_views_stay_valid() {
    let source = r#"vela! 0.9;
        params!(x:ℝ[0,496]=0);
        svg! "0 0 512 64" {
            rect! 0 0 512 64 fill=black;
            rect! $x 16 16 16 fill=red;
        }"#;
    let engine = Engine::default();
    let rev = engine
        .open(
            "game.vela",
            Files::from([("game.vela".into(), Arc::from(source))]),
        )
        .unwrap();
    let cancel = CancelToken::default();
    let log = History::new(188i32, Arc::from([1i32; 8]), 2, |x, direction, _| {
        Ok((x + direction * 8).clamp(0, 496))
    });
    let observe = |history: &History<i32, i32>, tick: usize| {
        let mut stats = Stats::default();
        let x = history.observe(tick, &cancel, &mut stats).unwrap();
        let query = Query::Verify {
            spec: FrameSpec {
                at: Time(tick as i64, 60),
                viewport_px: [512, 64],
                roi_px: Some([254, 20, 8, 8]),
            },
            rgba: [255, 0, 0, 255],
        };
        let bindings = Bindings::from([("x".into(), *x as f64)]);
        let answer = engine.evaluate(&rev, &bindings, query, &cancel).unwrap();
        (stats.0.get("state_steps").copied().unwrap_or(0), answer)
    };

    let (work, first) = observe(&log, 8);
    assert_eq!(work, 8);
    assert!(matches!(first.product, Product::Verified(None)));

    let corrected = log.revise(Arc::from([1, 1, 1, 1, 1, 1, -1, -1]));
    let (work, changed) = observe(&corrected, 8);
    assert_eq!(work, 2);
    assert_eq!(changed.stats.0["geometry_instances_built"], 1);
    assert_ne!(changed.input_sha256, first.input_sha256);
    let Product::Verified(Some(witness)) = changed.product else {
        panic!("The player moved out of the observed region")
    };
    assert_eq!(witness.at_px, [254, 20]);
    assert_eq!(witness.actual, [0, 0, 0, 255]);

    assert_eq!(observe(&corrected, 4).0, 0);
    let (work, replay) = observe(&log, 8);
    assert_eq!(work, 0);
    assert_eq!(replay.input_sha256, first.input_sha256);
    assert!(matches!(replay.product, Product::Verified(None)));
}
