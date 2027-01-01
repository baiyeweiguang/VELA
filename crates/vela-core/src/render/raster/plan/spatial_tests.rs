use super::{FrameIr, SpatialIndex};
use crate::raster::{reference, RenderCache};
use crate::scene::{
    CancelToken, Cap, FrameSpec, Geometry, Join, Node, NodeKind, Paint, Scene, Stats, Stroke, Verb,
    IDENTITY,
};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

fn rect(origin: usize, x: f64) -> Node {
    Node {
        id: None,
        origin,
        transform: IDENTITY,
        opacity: 1.,
        clip: None,
        kind: NodeKind::Draw {
            geometry: Arc::new(Geometry::Rect(x, 7., 11., 22.)),
            fill: Some(Paint::Solid([origin as u8, 70, 130, 198])),
            stroke: None,
            even_odd: false,
        },
    }
}

fn region(viewport_px: [u32; 2], roi: [u32; 4]) -> FrameSpec {
    FrameSpec {
        at: Default::default(),
        viewport_px,
        roi_px: Some(roi),
    }
}

#[test]
fn shuffled_draws_skip_distant_branches_on_a_large_viewport() {
    let viewport = [1 << 22; 2];
    let scene = Scene {
        size: viewport.map(f64::from),
        nodes: (0..4096)
            .map(|i| rect(i, ((i * 977) % 4096 * 1024 + 7) as f64))
            .collect::<Vec<_>>()
            .into(),
    };
    let cancel = CancelToken::default();
    let index = SpatialIndex::build(&scene, viewport, &cancel).unwrap();
    assert!(index.bytes() <= SpatialIndex::estimated_bytes(scene.nodes.len()));
    assert_eq!(SpatialIndex::estimated_bytes(usize::MAX), usize::MAX);
    for i in [0, 472, 1001, 4095] {
        let x = ((i * 977) % 4096 * 1024 + 9) as u32;
        let spec = region(viewport, [x, 8, 3, 5]);
        let mut stats = Stats::default();
        let ir = index.plan(&scene, &spec, &cancel, &mut stats).unwrap();
        assert_eq!(ir.candidates()[0].origin, i);
        assert_eq!(stats.0["spatial_candidates"], 1);
        assert!(stats.0["spatial_nodes_visited"] <= 32);
        assert!(stats.0["spatial_branches_visited"] <= 15);
    }
}

#[test]
fn repeated_crops_match_reference_with_shared_groups_stroke_and_large_offsets() {
    let mut rebased = rect(202, 1e20);
    rebased.transform[4] = -1e20;
    let mut stroke = rect(201, 0.);
    stroke.kind = NodeKind::Draw {
        geometry: Arc::new(Geometry::Path(Arc::from([
            Verb::Move(245., 4.),
            Verb::Quad(254., 14., 253., 30.),
        ]))),
        fill: None,
        stroke: Some(Stroke {
            paint: Paint::Solid([230, 9, 80, 255]),
            width: 14.,
            cap: Cap::Square,
            join: Join::Miter,
            miter_limit: 5.,
            dash: Arc::from([]),
            dash_offset: 0.,
        }),
        even_odd: false,
    };
    let inner = Node {
        id: None,
        origin: 203,
        transform: [1., 0., 0.04, 1., 0.2, 0.5],
        opacity: 0.72,
        clip: Some(Arc::new(Geometry::Circle(254.2, 17., 19.7))),
        kind: NodeKind::Group(vec![stroke, rect(204, 253.3)].into()),
    };
    let mut layer = Node {
        id: None,
        origin: 205,
        transform: IDENTITY,
        opacity: 0.45,
        clip: None,
        kind: NodeKind::Group(vec![rect(206, 249.), inner, rect(207, 263.)].into()),
    };
    let mut nodes: Vec<_> = (0..90).map(|i| rect(i, ((i * 103) % 530) as f64)).collect();
    nodes.insert(3, layer.clone());
    layer.transform[4] = 255.;
    nodes.insert(53, layer);
    nodes.push(rebased);
    let scene = Scene {
        size: [525., 42.],
        nodes: nodes.into(),
    };
    let viewport = [525, 63];
    let cancel = CancelToken::default();
    let cache = RenderCache::default();
    let index = SpatialIndex::build(&scene, viewport, &cancel).unwrap();
    assert!(index.bytes() <= SpatialIndex::estimated_bytes(105));
    for roi in [
        [502, 6, 23, 57],
        [256, 14, 4, 31],
        [3, 14, 2, 7],
        [224, 8, 96, 42],
        [0, 0, 525, 63],
    ] {
        let spec = region(viewport, roi);
        let mut stats = Stats::default();
        let ir = index.plan(&scene, &spec, &cancel, &mut stats).unwrap();
        let plain = FrameIr::plan(&scene, &spec, &cancel).unwrap();
        let candidates = |ir: &FrameIr<'_>| {
            ir.candidates()
                .into_iter()
                .map(|c| (c.origin, c.bounds_px))
                .collect::<Vec<_>>()
        };
        assert_eq!(candidates(&ir), candidates(&plain));
        assert_eq!(
            ir.rasterize(&cache, &cancel, &mut stats).unwrap(),
            reference(&scene, &spec, &cancel, &mut stats).unwrap()
        );
    }
}

#[test]
fn changes_to_content_or_scale_cannot_reuse_stale_bounds() {
    let cancel = CancelToken::default();
    let mut scene = Scene {
        size: [1024., 64.],
        nodes: vec![rect(10, 516.)].into(),
    };
    let viewport = [1024, 64];
    let index = SpatialIndex::build(&scene, viewport, &cancel).unwrap();
    let check = |scene: &Scene, viewport, origin| {
        let spec = region(viewport, [124, 8, 13, 7]);
        let ir = index
            .plan(scene, &spec, &cancel, &mut Stats::default())
            .unwrap();
        assert_eq!(ir.candidates()[0].origin, origin);
    };
    check(&scene, [256, 64], 10);
    scene.size[0] *= 4.;
    check(&scene, viewport, 10);
    scene.size[0] /= 4.;
    Arc::make_mut(&mut scene.nodes)[0] = rect(11, 126.);
    check(&scene, viewport, 11);
}

#[test]
fn overflow_in_a_clipped_group_is_only_reported_when_reached() {
    let mut bad = rect(71, 1e308);
    bad.transform[0] = 2.;
    let scene = Scene {
        size: [768., 64.],
        nodes: vec![Node {
            id: None,
            origin: 70,
            transform: IDENTITY,
            opacity: 0.5,
            clip: Some(Arc::new(Geometry::Rect(640., 4., 80., 30.))),
            kind: NodeKind::Group(vec![bad].into()),
        }]
        .into(),
    };
    let cancel = CancelToken::default();
    let index = SpatialIndex::build(&scene, [768, 64], &cancel).unwrap();
    for x in [20, 644] {
        let spec = region([768, 64], [x, 6, 1, 1]);
        let indexed = index
            .plan(&scene, &spec, &cancel, &mut Stats::default())
            .err();
        assert_eq!(indexed, FrameIr::plan(&scene, &spec, &cancel).err());
        assert_eq!(
            indexed.map(|e| (e.code, e.origin)),
            (x == 644).then_some(("E_NUMERIC".to_owned(), 71))
        );
    }
}

#[test]
fn cancellation_interrupts_both_build_and_query() {
    fn token() -> CancelToken {
        let polls = AtomicUsize::new(0);
        CancelToken::new(move || polls.fetch_add(1, Ordering::Relaxed) == 3)
    }
    let scene = Scene {
        size: [1024., 64.],
        nodes: vec![rect(9, 10.); 512].into(),
    };
    let spec = region([1024, 64], [12, 8, 1, 1]);
    assert_eq!(
        SpatialIndex::build(&scene, spec.viewport_px, &token())
            .err()
            .unwrap()
            .code,
        "E_CANCELLED"
    );
    let index = SpatialIndex::build(&scene, spec.viewport_px, &CancelToken::default()).unwrap();
    assert_eq!(
        index
            .plan(&scene, &spec, &token(), &mut Stats::default())
            .err()
            .unwrap()
            .code,
        "E_CANCELLED"
    );
}
