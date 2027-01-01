use super::*;
use crate::scene::{
    Cap, Color, Geometry, Join, Node, NodeKind, Paint, Stroke, Time, Verb, IDENTITY,
};
use std::sync::Arc;

const RED: Color = [255, 0, 0, 255];
const BLUE: Color = [0, 0, 255, 255];
const CLEAR: Color = [0; 4];

fn draw(geometry: Geometry, paint: Paint) -> Node {
    Node {
        id: None,
        origin: 17,
        transform: IDENTITY,
        opacity: 1.,
        clip: None,
        kind: NodeKind::Draw {
            geometry: Arc::new(geometry),
            fill: Some(paint),
            stroke: None,
            even_odd: false,
        },
    }
}
fn rect(x: f64, y: f64, w: f64, h: f64, color: Color) -> Node {
    draw(Geometry::Rect(x, y, w, h), Paint::Solid(color))
}
fn scene(size: [u32; 2], nodes: Vec<Node>) -> (Scene, FrameSpec) {
    (
        Scene {
            size: size.map(f64::from),
            nodes: nodes.into(),
        },
        FrameSpec {
            at: Time::default(),
            viewport_px: size,
            roi_px: None,
        },
    )
}
fn run(scene: &Scene, spec: &FrameSpec, cache: &RenderCache) -> (Frame, Stats) {
    let mut stats = Stats::default();
    let frame = render(scene, spec, cache, &CancelToken::default(), &mut stats).unwrap();
    (frame, stats)
}
fn pixel(frame: &Frame, x: u32, y: u32) -> Color {
    let i = 4 * ((y - frame.origin_px[1]) * frame.size[0] + x - frame.origin_px[0]) as usize;
    frame.pixels[i..i + 4].try_into().unwrap()
}
fn compare_crop(frame: &Frame, full: &Frame) {
    for row in 0..frame.size[1] {
        let y = frame.origin_px[1] + row;
        for col in 0..frame.size[0] {
            let x = frame.origin_px[0] + col;
            assert_eq!(pixel(frame, x, y), pixel(full, x, y), "pixel ({x},{y})");
        }
    }
}

#[test]
fn opaque_rectangle_and_compact_non_aligned_crop() {
    let ink = [17, 34, 51, 255];
    let (scene, mut spec) = scene([64; 2], vec![rect(0., 0., 64., 64., ink)]);
    let cache = RenderCache::default();
    let (full, _) = run(&scene, &spec, &cache);
    assert!(full.pixels.chunks_exact(4).all(|p| p == ink));
    spec.roi_px = Some([8, 9, 16, 17]);
    let (roi, stats) = run(&scene, &spec, &cache);
    assert_eq!(roi.size, [16, 17]);
    assert_eq!(roi.origin_px, [8, 9]);
    assert_eq!(roi.pixels.len(), 4 * 16 * 17);
    assert_eq!(stats.0["tile_hits"], 1);
    assert_eq!(stats.0["computed_pixels"], 0);
    compare_crop(&roi, &full);
}

#[test]
fn group_opacity_after_child_overlap_and_clip() {
    let group = Node {
        id: None,
        origin: 23,
        transform: [1., 0., 0., 1., 10., 4.],
        opacity: 0.5,
        clip: Some(Arc::new(Geometry::Rect(0., 0., 24., 24.))),
        kind: NodeKind::Group(
            vec![rect(0., 0., 20., 20., RED), rect(8., 0., 20., 20., BLUE)].into(),
        ),
    };
    let (s, spec) = scene([50; 2], vec![group.clone()]);
    let cache = RenderCache::default();
    let (frame, _) = run(&s, &spec, &cache);
    assert_eq!(pixel(&frame, 13, 8), [128, 0, 0, 128]);
    assert_eq!(pixel(&frame, 21, 8), [0, 0, 128, 128]);
    assert_eq!(pixel(&frame, 35, 8), CLEAR);
    let (edited, _) = scene([50; 2], vec![rect(0., 0., 50., 50., RED), group]);
    let (changed, stats) = run(&edited, &spec, &cache);
    assert_eq!(stats.0["layer_hits"], 1);
    assert_eq!(pixel(&changed, 21, 8), [128, 0, 128, 255]);
}

#[test]
fn cross_grid_curve_dashes_gradient_and_partial_boundary() {
    use Verb::*;
    let stops = Arc::from([(0., RED), (1., BLUE)]);
    let sky = draw(
        Geometry::Rect(0., 0., 525., 270.),
        Paint::Gradient(Arc::new(crate::scene::Gradient::Linear {
            start: [0., 0.],
            end: [525., 0.],
            stops: Arc::clone(&stops),
            transform: IDENTITY,
        })),
    );
    let mut curve = draw(
        Geometry::Path(Arc::from([
            Move(0., 120.),
            Quad(268., -90., 530., 120.),
            Cubic(490., 330., 105., 275., 0., 120.),
            Close,
        ])),
        Paint::Gradient(Arc::new(crate::scene::Gradient::Radial {
            center: [263., 118.],
            radius: 210.,
            focal: [260., 120.],
            stops,
            transform: IDENTITY,
        })),
    );
    curve.clip = Some(Arc::new(Geometry::Ellipse(250., 140., 265., 126.)));
    curve.opacity = 0.7;
    curve.transform = [1., 0.05, 0., 1., 1.25, 0.75];
    if let NodeKind::Draw { stroke, .. } = &mut curve.kind {
        *stroke = Some(Stroke {
            paint: Paint::Solid([0, 255, 0, 255]),
            width: 7.,
            cap: Cap::Square,
            join: Join::Round,
            miter_limit: 4.,
            dash: Arc::from([7., 3., 2.]),
            dash_offset: 1.5,
        });
    }
    let (s, mut spec) = scene([525, 270], vec![sky, curve]);
    let cache = RenderCache::default();
    let full = reference(&s, &spec, &CancelToken::default(), &mut Stats::default()).unwrap();
    assert!(pixel(&full, 0, 1)[0] > 250 && pixel(&full, 524, 1)[2] > 250);
    assert!(full.pixels.chunks_exact(4).any(|p| p[1] > 150));
    for roi in [
        [510, 244, 15, 26],
        [245, 21, 22, 229],
        [0, 0, 1, 1],
        [249, 249, 24, 12],
    ] {
        spec.roi_px = Some(roi);
        let (part, _) = run(&s, &spec, &cache);
        compare_crop(&part, &full);
    }
}

#[test]
fn current_candidates_include_arrivals_and_respect_order() {
    let cache = RenderCache::default();
    let background = rect(0., 0., 768., 64., [9, 10, 11, 255]);
    let mut a = rect(2., 0., 45., 32., RED);
    let mut b = rect(8., 0., 45., 32., BLUE);
    let (mut s, mut spec) = scene([768, 64], vec![background.clone(), a.clone(), b.clone()]);
    let (full, _) = run(&s, &spec, &cache);
    assert_eq!(pixel(&full, 10, 2), BLUE);
    s.nodes = vec![background.clone(), b.clone(), a.clone()].into();
    let (reordered, stats) = run(&s, &spec, &cache);
    assert_eq!(stats.0["tile_hits"], 2);
    assert_eq!(pixel(&reordered, 10, 2), RED);
    a.transform[4] = 515.;
    b.origin = 1234;
    s.nodes = vec![background.clone(), b.clone(), a.clone()].into();
    let (moved, stats) = run(&s, &spec, &cache);
    assert_eq!(stats.0["tile_hits"], 1);
    assert_eq!(pixel(&moved, 10, 2), BLUE);
    assert_eq!(pixel(&moved, 520, 2), RED);
    spec.roi_px = Some([515, 0, 40, 32]);
    for nodes in [vec![background.clone(), b.clone()], vec![background, b, a]] {
        s.nodes = nodes.into();
        let (part, _) = run(&s, &spec, &cache);
        assert_eq!(
            part,
            reference(&s, &spec, &CancelToken::default(), &mut Stats::default()).unwrap()
        );
    }
    spec.roi_px = Some([10, 2, 1, 1]);
    let candidates = inspect(&s, &spec, &CancelToken::default()).unwrap();
    assert_eq!(
        candidates.iter().map(|c| c.origin).collect::<Vec<_>>(),
        [17, 1234]
    );
}

#[test]
fn rebase_before_cast_and_cull_other_pages() {
    let far = 1e12;
    let mut item = rect(far, far, 3., 4., RED);
    item.transform[4] = -far + 11.;
    item.transform[5] = -far + 12.;
    let mut nodes = vec![rect(560., 0., 60., 50., BLUE); 64];
    nodes.push(item);
    let (s, mut spec) = scene([768, 70], nodes);
    spec.roi_px = Some([10, 11, 5, 7]);
    let (part, stats) = run(&s, &spec, &RenderCache::default());
    assert_eq!(pixel(&part, 10, 12), CLEAR);
    assert_eq!(pixel(&part, 11, 12), RED);
    assert_eq!(pixel(&part, 13, 15), RED);
    assert_eq!(pixel(&part, 14, 15), CLEAR);
    assert_eq!(stats.0["ops_considered"], 1);
    assert_eq!(stats.0["computed_pixels"], 256 * 70);
}

#[test]
fn cache_eviction_origin_rebind_and_cancel() {
    let cache = RenderCache::new(16 * 16 * 4 + 512);
    for color in [RED, BLUE, RED] {
        let (mut s, spec) = scene([16; 2], vec![rect(0., 0., 16., 16., color)]);
        let (f, stats) = run(&s, &spec, &cache);
        assert_eq!(pixel(&f, 1, 1), color);
        assert_eq!(stats.0["tile_draws"], 1);
        Arc::make_mut(&mut s.nodes)[0].origin = 108;
        assert_eq!(run(&s, &spec, &cache).1 .0["tile_hits"], 1);
        assert_eq!(
            inspect(&s, &spec, &CancelToken::default()).unwrap()[0].origin,
            108
        );
        let token = CancelToken::default();
        token.cancel();
        assert_eq!(
            render(&s, &spec, &cache, &token, &mut Stats::default())
                .unwrap_err()
                .code,
            "E_CANCELLED"
        );
        assert!(cache.bytes() <= 16 * 16 * 4 + 512);
    }
    cache.clear();
    assert_eq!(cache.bytes(), 0);
}

/// Reproducible backend-only comparison. Scene construction, I/O and PNG
/// encoding are outside the timer. All four modes deliver the same crop.
#[test]
#[ignore = "run with cargo test -p vela-core --release render_water -- --ignored --nocapture"]
fn render_water() {
    use std::time::Instant;
    let (mut s, mut spec) = scene(
        [1920, 1080],
        (0..430)
            .map(|i| {
                let x = ((i * 157) % 1790) as f64;
                let y = ((i * 263) % 1020) as f64;
                draw(
                    Geometry::Path(Arc::from([
                        Verb::Move(x, y),
                        Verb::Quad(x + 32., y - 15., x + 110., y + 4.),
                        Verb::Quad(x + 55., y + 24., x, y),
                        Verb::Close,
                    ])),
                    Paint::Solid(RED),
                )
            })
            .collect(),
    );
    spec.roi_px = Some([847, 525, 128, 180]);
    let cache = RenderCache::default();
    let cold = RenderCache::new(0);
    let cancel = CancelToken::default();
    let mut samples: [Vec<u128>; 4] = Default::default();
    for round in 0..23 {
        for node in Arc::make_mut(&mut s.nodes) {
            if let NodeKind::Draw { fill, .. } = &mut node.kind {
                *fill = Some(Paint::Solid([round, 130, 255, 255]));
            }
        }
        let mut expected = None;
        for (mode, times) in samples.iter_mut().enumerate() {
            let mut stats = Stats::default();
            let start = Instant::now();
            let frame = match mode {
                0 => reference(&s, &spec, &cancel, &mut stats).unwrap(),
                1 => render(&s, &spec, &cold, &cancel, &mut stats).unwrap(),
                _ => render(&s, &spec, &cache, &cancel, &mut stats).unwrap(),
            };
            let us = start.elapsed().as_micros();
            if round == 0 {
                println!("mode {mode} first {us}us {:?}", stats.0);
            }
            if round >= 3 {
                times.push(us);
            }
            if let Some(expected) = &expected {
                assert_eq!(expected, &frame);
            } else {
                expected = Some(frame);
            }
        }
    }
    for (mode, times) in samples.iter_mut().enumerate() {
        times.sort_unstable();
        println!("mode {mode} n=20 p50={}us p95={}us", times[9], times[18]);
    }
}

#[test]
fn rebased_bounds_include_far_cells() {
    for mut node in [
        rect(1e20, 0., 512., 32., RED),
        draw(Geometry::Circle(1e20, 0., 512.), Paint::Solid(RED)),
        draw(Geometry::Ellipse(1e20, 0., 512., 32.), Paint::Solid(RED)),
    ] {
        node.transform[4] = -1e20;
        let (s, mut spec) = scene([512, 32], vec![node]);
        spec.roi_px = Some([400, 8, 1, 1]);
        let (f, _) = run(&s, &spec, &RenderCache::default());
        assert_eq!(pixel(&f, 400, 8), RED);
    }
}

#[test]
fn compact_layers_match_untrimmed_composition_and_mask_phase() {
    let mut dot = draw(
        Geometry::Circle(255.3, 123.6, 8.4),
        Paint::Solid([87, 211, 95, 180]),
    );
    dot.opacity = 0.73;
    let mut layer = Node {
        id: None,
        origin: 23,
        transform: IDENTITY,
        opacity: 0.45,
        clip: Some(Arc::new(Geometry::Circle(252.8, 125.5, 10.7))),
        kind: NodeKind::Group(vec![dot, rect(248., 119., 10., 6., RED)].into()),
    };
    let mut empty = rect(9., 8., 3., 4., CLEAR);
    empty.opacity = 0.6;
    let cache = RenderCache::default();
    for (i, bg) in [BLUE, [26, 23, 99, 155]].into_iter().enumerate() {
        layer.opacity += 0.05;
        let (s, spec) = scene(
            [271, 185],
            vec![rect(0., 0., 271., 185., bg), layer.clone(), empty.clone()],
        );
        let (frame, stats) = run(&s, &spec, &cache);
        let mut full = Stats::default();
        let expected = reference(&s, &spec, &CancelToken::default(), &mut full).unwrap();
        assert_eq!(frame, expected);
        assert!(stats.0["layer_composite_pixels"] * 32 < full.0["layer_composite_pixels"]);
        if i == 0 {
            assert!(cache.bytes() < 271 * 185 * 4 + 32 * 1024);
        } else {
            assert!(stats.0["layer_hits"] >= 2);
        }
    }
}

#[test]
fn isolated_content_is_not_a_whole_tile_entry() {
    let cache = RenderCache::default();
    let child = rect(11., 13., 1., 1., RED);
    let mut translucent = child.clone();
    translucent.opacity = 0.5;
    let (s, spec) = scene([256, 256], vec![translucent]);
    let (frame, _) = run(&s, &spec, &cache);
    assert_eq!(pixel(&frame, 11, 13), [128, 0, 0, 128]);
    let (opaque, _) = scene([256, 256], vec![child]);
    let (frame, stats) = run(&opaque, &spec, &cache);
    assert_eq!(stats.0["tile_hits"], 0);
    assert_eq!(pixel(&frame, 11, 13), RED);
    assert_eq!(pixel(&frame, 10, 13), CLEAR);
}

#[test]
fn repaint_dirty_footprints_in_order_and_preserve_outstanding_frames() {
    let background = rect(0., 0., 512., 80., [9, 80, 11, 255]);
    let block = rect(10., 12., 50., 20., BLUE);
    let moving = |x| rect(x, 10., 10., 16., RED);
    let cache = RenderCache::new(2 << 20);
    let (mut scene, mut spec) = scene(
        [512, 80],
        vec![background.clone(), block.clone(), moving(12.)],
    );
    let oracle = |s: &Scene, spec: &FrameSpec| {
        reference(s, spec, &CancelToken::default(), &mut Stats::default()).unwrap()
    };
    let (first, _) = run(&scene, &spec, &cache);
    assert_eq!(first, oracle(&scene, &spec));
    scene.nodes = vec![background.clone(), block.clone(), moving(19.)].into();
    let (second, stats) = run(&scene, &spec, &cache);
    assert_eq!(second, oracle(&scene, &spec));
    assert_eq!(stats.0["tile_hits"], 1);
    assert_eq!(stats.0["tile_updates"], 1);
    assert_eq!(stats.0["computed_pixels"], 17 * 16);
    assert_eq!(pixel(&second, 14, 14), BLUE);
    assert_eq!(pixel(&first, 14, 14), RED);
    for nodes in [
        vec![background.clone(), moving(19.), block.clone()],
        vec![block.clone(), moving(250.)],
        vec![moving(260.)],
        vec![moving(-4.), block.clone(), moving(240.)],
        vec![block, moving(12.), background],
    ] {
        scene.nodes = nodes.into();
        spec.roi_px = Some([8, 10, 270, 17]);
        assert_eq!(run(&scene, &spec, &cache).0, oracle(&scene, &spec));
        spec.roi_px = None;
        assert_eq!(run(&scene, &spec, &cache).0, oracle(&scene, &spec));
        assert!(cache.bytes() <= 2 << 20);
    }
}

#[test]
fn fractional_translucent_and_scaled_fills_still_use_the_path_backend() {
    let cache = RenderCache::default();
    for mut item in [
        rect(1.1, 2., 4., 4., RED),
        rect(1., 2., 4.2, 4., RED),
        rect(1., 2., 4., 4., [255, 1, 2, 240]),
        rect(1., 2., 4., 4., BLUE),
    ] {
        if let NodeKind::Draw {
            fill: Some(Paint::Solid(BLUE)),
            ..
        } = &item.kind
        {
            item.transform[0] = 0.75;
        }
        let (s, spec) = scene([64, 64], vec![rect(0., 0., 40., 40., RED), item]);
        let (output, stats) = run(&s, &spec, &cache);
        assert!(!stats.0.contains_key("tile_updates"));
        assert!(
            stats.0.contains_key("raster_paths_built") || stats.0.contains_key("raster_path_hits")
        );
        assert_eq!(
            output,
            reference(&s, &spec, &CancelToken::default(), &mut Stats::default()).unwrap()
        );
    }
}

#[test]
fn single_cell_frames_share_until_the_next_write() {
    let cache = RenderCache::new(1 << 20);
    let (mut s, mut spec) = scene([300, 80], vec![rect(250., 0., 42., 66., BLUE)]);
    spec.roi_px = Some([256, 0, 44, 80]);
    let (first, _) = run(&s, &spec, &cache);
    let (same, _) = run(&s, &spec, &cache);
    assert!(Arc::ptr_eq(&first.pixels, &same.pixels));
    s.nodes = vec![rect(256., 4., 3., 4., RED)].into();
    let (edited, stats) = run(&s, &spec, &cache);
    assert_eq!(stats.0["tile_updates"], 1);
    assert_eq!(&first.pixels[..4], &BLUE);
    assert_eq!(&edited.pixels[..4], &CLEAR);
    assert_eq!(
        edited,
        reference(&s, &spec, &CancelToken::default(), &mut Stats::default()).unwrap()
    );
    let small = RenderCache::new(44 * 80 * 4);
    assert_eq!(run(&s, &spec, &small).0, edited);
    assert_eq!(small.bytes(), 0);
}

mod pages;
