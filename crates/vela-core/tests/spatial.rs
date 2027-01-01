//! Full observations and later crops of the same frozen standard SVG.
use std::sync::Arc;
use vela_core::{
    scene::{Bindings, CancelToken, FrameSpec, Time},
    session::{Config, Engine, Files, Product, Query},
};

const SOURCE: &str = r#"vela! 0.9;
    svg! "0 0 32768 32" {
        for (let i=0; i<4096; i++) {
            rect! $(i*8) 0 5 24 fill=#123456;
        }
    }"#;

#[test]
fn complete_scene_supplies_a_single_index_to_distinct_observations() {
    let engine = Engine::new(Config::default());
    let revision = engine
        .open(
            "grid.vela",
            Files::from([("grid.vela".into(), Arc::from(SOURCE))]),
        )
        .unwrap();
    let run = |query| {
        engine
            .evaluate(&revision, &Bindings::new(), query, &CancelToken::default())
            .unwrap()
    };
    let full = FrameSpec {
        at: Time::default(),
        viewport_px: [32768, 32],
        roi_px: None,
    };
    let all = run(Query::Inspect(full.clone()));
    let Product::Inspect(items) = all.product else {
        panic!("Expected full candidate list")
    };
    assert_eq!(items.len(), 4096);
    assert!(!all.stats.0.contains_key("spatial_index_builds"));

    for (round, i) in [23, 1130, 4086].into_iter().enumerate() {
        let roi = FrameSpec {
            roi_px: Some([i as u32 * 8 + 2, 7, 1, 1]),
            ..full.clone()
        };
        let result = run(Query::Inspect(roi.clone()));
        let counters = result.stats.0;
        assert_eq!(counters["scene_hits"], 1);
        let counter = if round == 0 {
            "spatial_index_builds"
        } else {
            "spatial_index_hits"
        };
        assert_eq!(counters[counter], 1);
        assert!(counters["spatial_nodes_visited"] < 128);
        let Product::Inspect(found) = result.product else {
            panic!("Expected visible candidates")
        };
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].origin, items[i].origin);
        assert_eq!(found[0].bounds_px, items[i].bounds_px);
        let verified = run(Query::Verify {
            spec: roi,
            rgba: [18, 52, 86, 255],
        });
        assert!(matches!(verified.product, Product::Verified(None)));
        assert_eq!(verified.stats.0["spatial_index_hits"], 1);
    }
    let resized = FrameSpec {
        viewport_px: [65536, 32],
        roi_px: Some([34, 7, 1, 1]),
        ..full
    };
    let fresh = run(Query::Inspect(resized));
    assert_eq!(fresh.stats.0["spatial_index_builds"], 1);
    let Product::Inspect(found) = fresh.product else {
        panic!("Expected scaled candidates")
    };
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].bounds_px, [30., 0., 44., 26.]);
    assert!(engine.resident().cache_bytes <= Config::default().cache_bytes);
}
