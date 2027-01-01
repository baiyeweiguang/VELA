use super::*;
use crate::scene::columns::{Columns, Directory, Material, Page, Shape, ROWS};

const SOLID: Material = Material {
    fill: RED,
    stroke: None,
    opacity: 1.,
};

fn grid(count: usize) -> Arc<Columns> {
    let mut pages = Directory::default();
    for k in 0..count.div_ceil(ROWS) {
        let mut page = Page::new(Shape::Rect, [0.; 4], SOLID, 1);
        for j in 0..ROWS {
            let i = k * ROWS + j;
            page.put_geometry(
                j,
                Shape::Rect,
                [(i % 128) as f64 * 4., (i / 128) as f64 * 4., 3., 3.],
                None,
            );
        }
        pages.put(k, Arc::new(page), 0);
    }
    Columns::seal(pages, count, None, vec![])
}

type Row = (usize, Shape, [f64; 4], Material);

fn edit(base: &Columns, updates: &[Row]) -> Arc<Columns> {
    let mut pages = base.pages.clone();
    let mut changes = Vec::new();
    for &(i, shape, args, material) in updates {
        let mut page = (**pages.page(i / ROWS)).clone();
        page.put_geometry(i % ROWS, shape, args, None);
        page.put_material(i % ROWS, material, 1);
        pages.put(i / ROWS, Arc::new(page), 0);
        changes.push(i);
    }
    Columns::seal(pages, base.len(), Some(base.id()), changes)
}

fn check(snapshot: &Arc<Columns>, cache: &RenderCache, viewport: [u32; 2]) -> (Frame, Stats) {
    let (mut s, mut spec) = scene([512, 256], vec![]);
    s.nodes = snapshot.clone().into();
    spec.viewport_px = viewport;
    let (frame, stats) = run(&s, &spec, cache);
    let oracle = reference(&s, &spec, &CancelToken::default(), &mut Stats::default()).unwrap();
    assert!(
        frame == oracle,
        "first mismatched byte {:?}",
        frame
            .pixels
            .iter()
            .zip(oracle.pixels.iter())
            .position(|(x, y)| x != y)
    );
    (frame, stats)
}

#[test]
fn sparse_column_edits_visit_only_changed_rows_and_intersections() {
    let cache = RenderCache::default();
    let n = 4097;
    let base = grid(n);
    let (retained, cold) = check(&base, &cache, [512, 256]);
    assert_eq!(cold.0["frame_rows_updated"], n as u64);
    let moved = edit(&base, &[(0, Shape::Rect, [500., 160., 3., 3.], SOLID)]);
    let (new, update) = check(&moved, &cache, [512, 256]);
    assert_eq!(pixel(&retained, 1, 1), RED);
    assert_eq!(pixel(&retained, 501, 161), CLEAR);
    assert_eq!(pixel(&new, 1, 1), CLEAR);
    assert_eq!(pixel(&new, 501, 161), RED);
    assert_eq!(update.0["frame_rows_updated"], 1);
    assert!(update.0["ops_considered"] <= 64);
    assert_eq!(update.0["computed_pixels"], 18);
    assert_eq!(update.0["frame_copy_bytes"], retained.pixels.len() as u64);
    let (again, hit) = check(&moved, &cache, [512, 256]);
    assert!(Arc::ptr_eq(&new.pixels, &again.pixels));
    assert_eq!(hit.0["computed_pixels"], 0);
    let ptr = new.pixels.as_ptr();
    drop((new, again));
    let blue = edit(
        &moved,
        &[(
            0,
            Shape::Rect,
            [500., 160., 3., 3.],
            Material {
                fill: BLUE,
                ..SOLID
            },
        )],
    );
    let (repaint, ink) = check(&blue, &cache, [512, 256]);
    assert_eq!(repaint.pixels.as_ptr(), ptr);
    assert_eq!(pixel(&repaint, 501, 161), BLUE);
    assert_eq!(ink.0["computed_pixels"], 9);
    assert_eq!(ink.0["tile_hits"], 1);
    assert_eq!(ink.0["frame_rows_updated"], 1);
    assert_eq!(retained.pixels[0..4], RED);
}

#[test]
fn ordered_alpha_stroke_and_motion_match_global_cell_reference() {
    let cache = RenderCache::default();
    let base = grid(257);
    let glass = Material {
        fill: [32, 255, 82, 200],
        stroke: Some((BLUE, 2.2)),
        opacity: 0.65,
    };
    let cross = edit(
        &base,
        &[
            (4, Shape::Rect, [224., 0., 60., 32.], SOLID),
            (128, Shape::Circle, [256.5, 12., 15., 0.], glass),
            (
                209,
                Shape::Ellipse,
                [245.25, 16., 15., 6.],
                Material {
                    fill: BLUE,
                    ..SOLID
                },
            ),
            (
                256,
                Shape::Line,
                [243.25, 15., 263., 5.],
                Material {
                    fill: CLEAR,
                    ..glass
                },
            ),
        ],
    );
    check(&cross, &cache, [512, 256]);
    let under = edit(
        &cross,
        &[(
            4,
            Shape::Rect,
            [235., -8., 26., 26.],
            Material {
                fill: BLUE,
                ..SOLID
            },
        )],
    );
    let (_, dirty) = check(&under, &cache, [512, 256]);
    assert_eq!(dirty.0["frame_rows_updated"], 1);
    let gone = edit(
        &under,
        &[
            (128, Shape::Circle, [513., -50., 15., 0.], glass),
            (
                209,
                Shape::Ellipse,
                [245.25, 16., 15., 6.],
                Material {
                    opacity: 0.,
                    ..SOLID
                },
            ),
            (
                256,
                Shape::Line,
                [243.25, 15., 263., 5.],
                Material {
                    fill: CLEAR,
                    ..SOLID
                },
            ),
        ],
    );
    check(&gone, &cache, [512, 256]);
    // New viewport, fork and LRU eviction must be safe misses.
    for (snapshot, viewport) in [(&gone, [479, 231]), (&under, [512, 256])] {
        let (_, miss) = check(snapshot, &cache, viewport);
        assert_eq!(miss.0["frame_rows_updated"], snapshot.len() as u64);
    }
    cache.clear();
    let (_, miss) = check(&gone, &cache, [512, 256]);
    assert_eq!(miss.0["frame_rows_updated"], gone.len() as u64);
}

#[test]
fn cancellation_never_publishes_half_an_update() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let cache = RenderCache::default();
    let base = grid(500);
    let (old, _) = check(&base, &cache, [512, 256]);
    let next = edit(&base, &[(0, Shape::Rect, [420., 120., 3., 3.], SOLID)]);
    let (mut s, spec) = scene([512, 256], vec![]);
    s.nodes = next.clone().into();
    let polls = AtomicUsize::new(0);
    let cancel = CancelToken::new(move || polls.fetch_add(1, Ordering::Relaxed) >= 4);
    assert!(render(&s, &spec, &cache, &cancel, &mut Stats::default()).is_err());
    let (_, retry) = check(&next, &cache, [512, 256]);
    assert!(retry.0["frame_rows_updated"] > 0);
    assert_eq!(pixel(&old, 1, 1), RED);
    let no_cache = RenderCache::new(1024);
    check(&base, &no_cache, [512, 256]);
    let (_, miss) = check(&next, &no_cache, [512, 256]);
    assert_eq!(miss.0["frame_rows_updated"], next.len() as u64);
    assert!(no_cache.bytes() <= 1024);
}

#[test]
fn crops_preserve_global_sampling_and_reuse_only_their_own_surface() {
    let cache = RenderCache::default();
    let base = grid(1001);
    let (mut s, mut spec) = scene([512, 256], vec![]);
    s.nodes = base.clone().into();
    let (full, _) = run(&s, &spec, &cache);
    let region = [248, 2, 21, 11];
    spec.roi_px = Some(region);
    let (crop, stats) = run(&s, &spec, &cache);
    compare_crop(&crop, &full);
    assert_eq!(stats.0["frame_rows_updated"], 0);
    assert_eq!(stats.0["computed_pixels"], 0);
    cache.clear();
    let (partial, cold) = run(&s, &spec, &cache);
    assert_eq!(partial, crop);
    assert_eq!(cold.0["computed_pixels"], 21 * 11);

    let next = edit(
        &base,
        &[(
            62,
            Shape::Circle,
            [255.5, 6.25, 7., 0.],
            Material {
                fill: BLUE,
                opacity: 0.25,
                ..SOLID
            },
        )],
    );
    s.nodes = next.into();
    let (updated, stats) = run(&s, &spec, &cache);
    assert_eq!(stats.0["frame_rows_updated"], 1);
    assert_eq!(
        updated,
        reference(&s, &spec, &CancelToken::default(), &mut Stats::default()).unwrap()
    );
    spec.roi_px = Some([248, 2, 15, 11]);
    let (other, miss) = run(&s, &spec, &cache);
    assert_eq!(miss.0["frame_rows_updated"], base.len() as u64);
    compare_crop(&other, &updated);
    spec.roi_px = None;
    let (after, miss) = run(&s, &spec, &cache);
    assert_eq!(miss.0["frame_rows_updated"], base.len() as u64);
    compare_crop(&updated, &after);
}

#[test]
fn dense_refit_of_clustered_changes_preserves_distant_pixels() {
    let cache = RenderCache::default();
    let base = grid(2048);
    let (first, _) = check(&base, &cache, [512, 256]);
    let changes = (0..512)
        .map(|i| {
            let x = (i % 128) as f64 * 4.;
            let y = (i / 128) as f64 * 4.;
            (
                i,
                Shape::Rect,
                [x + 1., y, 3., 3.],
                Material {
                    fill: BLUE,
                    ..SOLID
                },
            )
        })
        .collect::<Vec<_>>();
    let next = edit(&base, &changes);
    let (after, stats) = check(&next, &cache, [512, 256]);
    assert_eq!(stats.0["frame_rows_updated"], 512);
    assert_eq!(stats.0["computed_pixels"], 512 * 15);
    assert_eq!(pixel(&first, 0, 0), RED);
    assert_eq!(pixel(&after, 0, 0), CLEAR);
    assert_eq!(pixel(&after, 1, 0), BLUE);
    assert_eq!(pixel(&after, 0, 16), RED);
}

#[test]
fn ordered_draw_runs_stay_shared_under_groups_and_unrelated_siblings() {
    use crate::scene::SceneNodes;
    let base = grid(4096);
    let moved = edit(&base, &[(0, Shape::Rect, [4., 0., 3., 3.], SOLID)]);
    let cache = RenderCache::default();
    let draw = |columns: Arc<Columns>, ink, dx| {
        let mut group = rect(0., 0., 0., 0., ink);
        group.transform = [1., 0., 0., 1., dx, 0.];
        let children = SceneNodes::concat(vec![
            columns.into(),
            vec![rect(1024., 100., 2., 4., ink), rect(264., 6., 4., 5., ink)].into(),
        ]);
        group.kind = NodeKind::Group(children.clone());
        let (scene, spec) = scene([512, 256], vec![group]);
        let (frame, stats) = run(&scene, &spec, &cache);
        assert!(!children.materialized());
        let reference = reference(
            &scene,
            &spec,
            &CancelToken::default(),
            &mut Stats::default(),
        )
        .unwrap();
        assert!(frame == reference);
        (frame, stats)
    };
    let initial = draw(base, BLUE, 0.).0;
    let (shifted, sparse) = draw(moved.clone(), BLUE, 0.);
    assert_eq!(sparse.0["frame_rows_updated"], 1);
    assert!(sparse.0["ops_considered"] <= 32);
    assert_eq!(pixel(&initial, 1, 1), RED);
    assert_eq!(pixel(&shifted, 1, 1), CLEAR);
    let (_, changed) = draw(moved.clone(), [10, 50, 20, 150], 0.);
    assert_eq!(changed.0["frame_rows_updated"], 1);
    draw(moved, BLUE, 3.25);
}

#[test]
fn small_transparent_layers_match_full_cell_across_edges_and_crops() {
    let cache = RenderCache::default();
    let mut seed = 7719u64;
    let mut number = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 32) as f64 / (1u64 << 32) as f64
    };
    let glass = Material {
        fill: [210, 77, 41, 181],
        stroke: None,
        opacity: 0.625,
    };
    let replacements: Vec<_> = (0..81)
        .map(|i| {
            let shape = [Shape::Rect, Shape::Circle, Shape::Ellipse][i % 3];
            let x = [0., 256., 512.][i % 9 / 3] + number() * 16. - 8.;
            let y = [0., 128., 256.][i / 9 % 3] + number() * 12. - 6.;
            let material = Material {
                fill: if i % 2 == 0 { glass.fill } else { BLUE },
                ..glass
            };
            (
                i,
                shape,
                [x, y, number() * 9. + 1., number() * 12. + 1.],
                material,
            )
        })
        .collect();
    let base = edit(&grid(81), &replacements);
    let (_, cold) = check(&base, &cache, [512, 256]);
    assert!(cold.0["small_layer_draws"] > 10);
    let moved = edit(
        &base,
        &[(0, Shape::Rect, [235.25, 124.75, 32., 10.], glass)],
    );
    let (full, _) = check(&moved, &cache, [512, 256]);
    let (mut s, mut spec) = scene([512, 256], vec![]);
    s.nodes = moved.clone().into();
    spec.roi_px = Some([250, 120, 12, 16]);
    compare_crop(&run(&s, &spec, &cache).0, &full);
    // Scaling selects the ordinary pass.
    let (_, scaled) = check(&moved, &cache, [384, 192]);
    assert_eq!(scaled.0.get("small_layer_draws"), None);
}
