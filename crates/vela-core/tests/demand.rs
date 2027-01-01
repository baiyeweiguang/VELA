//! Cold VELA requests should evaluate work in the requested global cells.
use std::sync::Arc;
use vela_core::{
    scene::{Bindings, CancelToken, FrameSpec, Time},
    session::{Config, Engine, Files, Product, Query, Response, Revision},
};

const GRID: &str = r#"vela! 0.9;
svg! "0 0 10000 1000" {
    for(let i=0;i<100000;i++) {
        rect! $(i%1000*10) $(Math.floor(i/1000)*10) 6 6 fill=red;
    }
}"#;

fn open(source: &str, reference: bool) -> (Engine, Revision) {
    let engine = Engine::new(Config {
        reference,
        // One implicit SVG root plus 100,000 generated rectangles.
        options: vela_core::Options {
            limits: vela_core::Limits {
                nodes: 100_001,
                ..Default::default()
            },
            ..Default::default()
        },
        ..Default::default()
    });
    let rev = engine
        .open(
            "grid.vela",
            Files::from([("grid.vela".into(), Arc::from(source))]),
        )
        .unwrap();
    (engine, rev)
}

fn evaluate((engine, rev): &(Engine, Revision), q: Query) -> Response {
    engine
        .evaluate(rev, &Bindings::new(), q, &CancelToken::default())
        .unwrap()
}

fn spec(viewport_px: [u32; 2], roi: [u32; 4]) -> FrameSpec {
    FrameSpec {
        at: Time::default(),
        viewport_px,
        roi_px: Some(roi),
    }
}

#[test]
fn cold_grid_and_later_crops_of_the_same_cell() {
    let viewport = [10_000, 1000];
    let fast = open(GRID, false);
    let first = evaluate(&fast, Query::Inspect(spec(viewport, [4363, 222, 1, 1])));
    let Product::Inspect(candidates) = first.product else {
        panic!()
    };
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].origin, GRID.find("rect").unwrap());
    let s = first.stats.0;
    eprintln!(
        "For one cold cell in a 100,000-rectangle grid, the evaluator tested {} ranges, built {} nodes and skipped {}.",
        s["region_ranges"], s["scene_nodes_evaluated"], s["scene_nodes_skipped"]
    );
    assert!(s["scene_nodes_evaluated"] < 1500, "{s:?}");
    assert!(s["region_ranges"] < 2000, "{s:?}");
    assert!(s["program_ops"] + s["region_ops"] < 40_000, "{s:?}");
    assert_eq!(
        s["scene_nodes_evaluated"] + s["scene_nodes_skipped"],
        100_000
    );
    assert_eq!(s["scene_steps"] + s["scene_steps_skipped"], 200_001);

    // A second request in another corner of the same cell sees its own draws.
    let sibling = evaluate(&fast, Query::Frame(spec(viewport, [4593, 12, 1, 1])));
    let Product::Frame(frame) = sibling.product else {
        panic!()
    };
    assert_eq!(frame.pixels.as_ref(), &[255, 0, 0, 255]);
    assert_eq!(
        sibling.stats.0.get("scene_producers").copied().unwrap_or(0),
        0
    );

    // Cell coordinates alone do not identify the view.
    let scaled = evaluate(&fast, Query::Frame(spec([5000, 500], [4363, 222, 1, 1])));
    let Product::Frame(frame) = scaled.product else {
        panic!()
    };
    assert_eq!(frame.pixels.as_ref(), &[0; 4]);

    // Across a cell boundary, the ordered list including AA must equal the
    // complete unpruned list. Inspect exercises the reference without a
    // 10-megapixel raster in debug builds.
    let q = Query::Inspect(spec(viewport, [4603, 247, 26, 20]));
    let baseline = evaluate(&open(GRID, true), q.clone());
    let partial = evaluate(&fast, q);
    let items = |p| {
        let Product::Inspect(items) = p else { panic!() };
        items
            .iter()
            .map(|x| (x.origin, x.bounds_px))
            .collect::<Vec<_>>()
    };
    assert_eq!(items(partial.product), items(baseline.product));
}

#[test]
fn nested_loops_and_group_opacity_match_full_reference_pixels() {
    let src = r#"vela! 0.9;
        svg! "0 0 1024 32" {
            g! opacity=0.75 {
                for(let row=0; row<4; row++){
                    for(let col=0; col<256; col++){
                        rect! $(col*4) $(row*8) 5 7 fill=blue;
                        rect! $(col*4+1) $(row*8+1) 3 3 fill=red;
                    }
                }
            }
        }
    "#;
    let q = Query::Frame(spec([1024, 32], [252, 6, 16, 16]));
    let full = evaluate(&open(src, true), q.clone());
    let partial = evaluate(&open(src, false), q);
    let (Product::Frame(a), Product::Frame(b)) = (full.product, partial.product) else {
        panic!()
    };
    assert_eq!(a, b);
    assert!(partial.stats.0["scene_nodes_skipped"] > 800);
}
