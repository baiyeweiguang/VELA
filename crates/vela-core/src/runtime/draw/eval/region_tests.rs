use super::*;
use crate::{raster, runtime::draw::tests::program, scene::FrameSpec};

fn spec(viewport_px: [u32; 2], roi: [u32; 4]) -> FrameSpec {
    FrameSpec {
        viewport_px,
        roi_px: Some(roi),
        at: Time(1, 3),
    }
}

fn run(p: &DrawKernel, b: &Bindings, spec: &FrameSpec, regional: bool) -> Result<(Scene, Stats)> {
    let mut stats = Stats::default();
    let cancel = CancelToken::default();
    let cache = if regional {
        DrawCache::default()
    } else {
        DrawCache::new(0)
    };
    let view = regional.then_some((Some(spec.viewport_px), spec.region()?));
    let scene = p.instantiate(b, spec.at, &cache, &cancel, &mut stats, view)?;
    Ok((scene, stats))
}

fn compare_inspect(actual: &Scene, full: &Scene, spec: &FrameSpec) {
    let inspect = |scene| {
        raster::inspect(scene, spec, &CancelToken::default())
            .unwrap()
            .into_iter()
            .map(|c| (c.origin, c.bounds_px))
            .collect::<Vec<_>>()
    };
    let expected = inspect(full);
    assert!(!expected.is_empty());
    assert_eq!(inspect(actual), expected);
}

#[test]
fn parameter_changes_recheck_the_domain_and_default_viewport() {
    let p = program(
        r#"vela! 0.9;
        params!(n:ℕ[1,10000]=430);
        svg! "0 0 10000 20" {
            for(let i=0;i<n;i++) { rect! $i 0 1 1; }
        }
    "#,
    );
    assert!(!p.may_prune(&Bindings::new()));
    let b = Bindings::from([("n".into(), 10_000.)]);
    let view = spec([10_000, 20], [4369, 0, 3, 8]);
    let (actual, work) = run(&p, &b, &view, true).unwrap();
    let (full, _) = run(&p, &b, &view, false).unwrap();
    assert!(work.0["scene_nodes_evaluated"] < 300, "{work:?}");
    compare_inspect(&actual, &full, &spec(view.viewport_px, [4352, 0, 256, 20]));
    let mut stats = Stats::default();
    let auto = p
        .instantiate(
            &b,
            view.at,
            &DrawCache::new(0),
            &CancelToken::default(),
            &mut stats,
            Some((None, view.roi_px.unwrap())),
        )
        .unwrap();
    assert_eq!(actual, auto);
}

#[test]
fn time_is_fixed_and_both_sides_of_a_varying_branch_are_bounded() {
    let p = program(
        r#"vela! 0.9;
        svg! "0 0 8192 16" {
            for(let i=0;i<4096;i++){
                if(i%2===0){ rect! $(i+Math.sin(time)*8000) 0 1 1 fill=red; }
                else { rect! $(i+Math.sin(time)*8000) 0 1 1 fill=blue; }
            }
        }
    "#,
    );
    let b = Bindings::new();
    let view = spec([8192, 16], [3000, 0, 64, 1]);
    let (actual, work) = run(&p, &b, &view, true).unwrap();
    let (full, _) = run(&p, &b, &view, false).unwrap();
    assert!(work.0["scene_nodes_evaluated"] < 300, "{work:?}");
    compare_inspect(&actual, &full, &view);
}

#[test]
fn nested_layers_and_strokes_match_reference_pixels_and_order() {
    let p = program(
        r#"vela! 0.9;
        svg! "0 0 1280 80" {
            for(let row=0;row<5;row++) {
                g! opacity=0.65 {
                    for(let col=0;col<120;col++) {
                        circle! $(col*10) $(row*16) 8 fill=blue;
                        line! $(col*10) $(row*16) $(col*10) $(row*16+10) stroke=red stroke-width=8;
                    }
                }
            }
        }
    "#,
    );
    let b = Bindings::new();
    let view = spec([1024, 48], [250, 12, 20, 18]);
    let (actual, work) = run(&p, &b, &view, true).unwrap();
    let (full, baseline) = run(&p, &b, &view, false).unwrap();
    assert!(work.0["scene_nodes_skipped"] > 400, "{work:?}");
    assert_eq!(
        work.0["scene_steps"] + work.0["scene_steps_skipped"],
        baseline.0["scene_steps"]
    );
    assert_eq!(
        work.0["scene_nodes_evaluated"] + work.0["scene_nodes_skipped"],
        baseline.0["scene_nodes_evaluated"]
    );
    compare_inspect(&actual, &full, &view);
    let cancel = CancelToken::default();
    let expected = raster::reference(&full, &view, &cancel, &mut Stats::default()).unwrap();
    let frame = raster::render(
        &actual,
        &view,
        &raster::RenderCache::new(0),
        &cancel,
        &mut Stats::default(),
    )
    .unwrap();
    assert_eq!(frame, expected);
}

#[test]
fn group_and_draw_opacity_clamp_before_validation_in_both_views() {
    let p = program(
        r#"vela! 0.9; svg! "0 0 1024 16" {
            for(let i=0;i<1024;i++){
                g! opacity=$(i-1) {rect! $i 0 1 1 opacity=$(3-i);}
            }
        }"#,
    );
    let b = Bindings::new();
    let view = spec([1024, 16], [0, 0, 8, 8]);
    let (regional, work) = run(&p, &b, &view, true).unwrap();
    let (full, _) = run(&p, &b, &view, false).unwrap();
    assert!(work.0["scene_nodes_skipped"] > 1000, "{work:?}");
    for scene in [&regional, &full] {
        for (i, group, draw) in [(0, 0., 1.), (2, 1., 1.), (4, 1., 0.)] {
            assert_eq!(scene.nodes[i].opacity, group);
            let NodeKind::Group(children) = &scene.nodes[i].kind else {
                panic!()
            };
            assert_eq!(children[0].opacity, draw);
        }
    }
    compare_inspect(&regional, &full, &view);
}

#[test]
fn omitted_iterations_cannot_hide_errors_or_exhaustion() {
    let view = spec([2048, 16], [0, 0, 1, 1]);
    for (n, body, code) in [
        (1000, "rect! $i 0 $(1/(999-i)) 1;", "E_NUMERIC"),
        (1000, "rect! $i 0 $(998-i) 1;", "E_SCENE"),
        (
            1000,
            "rect! $i 0 1 1 stroke=blue stroke-width=$(998-i);",
            "E_SCENE",
        ),
        (1000, "rect! $i 0 1 1 opacity=$(1/(999-i));", "E_NUMERIC"),
        (
            1000,
            "g! opacity=$(1/(999-i)){rect! $i 0 1 1;}",
            "E_NUMERIC",
        ),
        (
            100_000,
            "rect! $i 0 1 1; if(i===99999){ circle! 0 1 1; }",
            "E_LIMIT",
        ),
        (500_000, "if(i===499999){}", "E_LIMIT"),
    ] {
        let p = program(&format!(
            r#"vela! 0.9; svg! "0 0 2048 16" {{
            for(let i=0;i<{n};i++){{{body}}}
        }}"#
        ));
        let b = Bindings::new();
        assert!(p.may_prune(&b));
        let expected = run(&p, &b, &view, false).unwrap_err();
        assert_eq!(expected.code, code, "{body}");
        assert_eq!(run(&p, &b, &view, true).unwrap_err(), expected, "{body}");
    }
}

#[test]
fn device_overflow_is_reported_even_for_an_offscreen_iteration() {
    let p = program(
        r#"vela! 0.9;
        svg! "0 0 1024 16" {
            for(let i=0;i<1000;i++){ rect! $(i===999?1e308:i) 0 1 1; }
        }
    "#,
    );
    let view = spec([2048, 16], [0, 0, 1, 1]);
    let inspect = |regional| {
        let (scene, _) = run(&p, &Bindings::new(), &view, regional).unwrap();
        raster::inspect(&scene, &view, &CancelToken::default()).unwrap_err()
    };
    assert_eq!(inspect(true), inspect(false));
}

#[test]
fn numeric_kernels_preserve_the_vms_signed_zeros() {
    use vela_stdlib::number::Function::{Max, Min, Round};
    for (k, x, y, expected) in [
        (Kernel::Math(Min), 0., -0., -0.0_f64),
        (Kernel::Math(Max), -0., 0., 0.),
        (Kernel::Math(Round), -0.5, 0., -0.),
        (Kernel::Binary(crate::ir::Op::Rem), -4., 2., -0.),
    ] {
        assert_eq!(math(k, x, y).to_bits(), expected.to_bits());
    }
}
