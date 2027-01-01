//! The resident compiler must parse the same VELA as a fresh build. Measure
//! the parser and numeric specialization separately on real revision edits.
use std::sync::Arc;
use vela_core::{
    scene::{Bindings, CancelToken, Frame, FrameSpec, Time},
    session::{Engine, Files, Patch, Product, Query, Revision},
};

const FILE: &str = "stripes.vela";

fn open(engine: &Engine, source: &str) -> Revision {
    engine
        .open(FILE, Files::from([(FILE.into(), Arc::from(source))]))
        .unwrap()
}

fn spec() -> FrameSpec {
    FrameSpec {
        at: Time::default(),
        viewport_px: [64, 64],
        roi_px: None,
    }
}

fn frame(engine: &Engine, rev: &Revision) -> Frame {
    let response = engine
        .evaluate(
            rev,
            &Bindings::new(),
            Query::Frame(spec()),
            &CancelToken::default(),
        )
        .unwrap();
    let Product::Frame(frame) = response.product else {
        panic!("expected a frame")
    };
    frame
}

fn stripes() -> String {
    let mut source =
        String::from("vela! 0.9;\n// 纹理\nparams!(op:ℝ[0,1]=1);\nsvg! \"0 0 64 64\" {\n");
    for x in 0..64 {
        source.push_str(&format!("rect! {x} 0 1 64 fill=#112233 opacity=$op;\n"));
    }
    source.push('}');
    source
}

#[test]
fn local_paint_edit_relowers_only_one_shape() {
    let source = stripes();
    let engine = Engine::default();
    let base = open(&engine, &source);
    let at = source.find("rect! 27 ").unwrap() + "rect! 27 0 1 64 fill=".len();
    let edited = engine
        .revise(
            &base,
            vec![Patch {
                start: Some(at),
                end: Some(at + 7),
                sha256: base.file_digest(FILE),
                ..Patch::replace(FILE, "#ff0000")
            }],
        )
        .unwrap();
    let stats = &edited.compile_stats().0;
    assert_eq!(
        stats["frontend_reused_bytes"] + stats["frontend_parsed_bytes"],
        source.len() as u64
    );
    assert!(
        stats["frontend_parsed_bytes"] < source.len() as u64 / 8,
        "{stats:?}"
    );
    // The edited rectangle and its containing svg get new IR instructions.
    assert_eq!(stats["ir_statements_lowered"], 2);
    assert_eq!(stats["ir_statements_reused"], 63);
    // Four coordinates and one color. The opacity reads a shared parameter.
    assert_eq!(stats["frontend_lowered_ops"], 5);
    assert_eq!(stats["frontend_reused_ops"], 63 * 5 + 3);
    let changed = frame(&engine, &edited);
    let original = frame(&engine, &base);
    assert_eq!(&changed.pixels[27 * 4..28 * 4], &[255, 0, 0, 255]);
    assert_eq!(&original.pixels[27 * 4..28 * 4], &[17, 34, 51, 255]);
    let fresh = Engine::default();
    let rev = open(&fresh, edited.source(FILE).unwrap());
    assert_eq!(changed, frame(&fresh, &rev));
}

#[test]
fn whole_file_replacement_can_shift_all_origins_and_change_the_default() {
    let source = stripes();
    let engine = Engine::default();
    let base = open(&engine, &source);
    let shifted = source
        .replace("// 纹理", "// 🌊 逐列绘制")
        .replace("]=1);", "]=0.5);");
    let edited = engine
        .revise(&base, vec![Patch::replace(FILE, &shifted)])
        .unwrap();
    let stats = &edited.compile_stats().0;
    assert!(stats["frontend_reused_bytes"] > shifted.len() as u64 * 7 / 8);
    assert_eq!(stats["frontend_lowered_ops"], 0);
    assert_eq!(stats["frontend_reused_ops"], 64 * 5 + 3);
    let response = engine
        .evaluate(
            &edited,
            &Bindings::new(),
            Query::Inspect(spec()),
            &CancelToken::default(),
        )
        .unwrap();
    let Product::Inspect(items) = response.product else {
        panic!("expected inspect records")
    };
    assert_eq!(items.len(), 64);
    assert_eq!(items[27].origin, shifted.find("rect! 27 ").unwrap());
    assert_ne!(frame(&engine, &base), frame(&engine, &edited));
}

#[test]
fn javascript_body_changes_keep_unedited_svg_and_recompute_outputs() {
    let source = stripes()
        .replace("svg! \"", "function bump(x){return x+1;}\nsvg! \"")
        .replace(
            "rect! 0 0 1 64 fill=#112233",
            "rect! $(bump(0)) 0 1 64 fill=#ff0000",
        );
    let engine = Engine::default();
    let base = open(&engine, &source);
    let changed = source.replace("x+1", "x+0");
    let next = engine
        .revise(&base, vec![Patch::replace(FILE, &changed)])
        .unwrap();
    assert!(next.compile_stats().0["frontend_reused_bytes"] > changed.len() as u64 * 7 / 8);
    assert_ne!(frame(&engine, &base), frame(&engine, &next));
}

#[test]
fn changed_length_reuses_shifted_siblings_and_reports_current_origins() {
    let source = stripes();
    let engine = Engine::default();
    let base = open(&engine, &source);
    let before = frame(&engine, &base);
    for index in [0, 32, 63] {
        let rect = format!("rect! {index} 0 1 ");
        let at = source.find(&rect).unwrap() + rect.len();
        let edited = engine
            .revise(
                &base,
                vec![Patch {
                    start: Some(at),
                    end: Some(at + 2),
                    ..Patch::replace(FILE, "$(64-1)")
                }],
            )
            .unwrap();
        let stats = &edited.compile_stats().0;
        assert_eq!(stats["ir_statements_lowered"], 2);
        assert_eq!(stats["ir_statements_reused"], 63);
        assert_eq!(stats["ir_statements_relocated"], 63 - index);
        let current = edited.source(FILE).unwrap();
        let response = engine
            .evaluate(
                &edited,
                &Bindings::new(),
                Query::Inspect(spec()),
                &CancelToken::default(),
            )
            .unwrap();
        let Product::Inspect(items) = response.product else {
            panic!("expected inspect records")
        };
        assert_eq!(items.len(), 64);
        for (i, item) in items.iter().enumerate() {
            assert_eq!(item.origin, current.find(&format!("rect! {i} ")).unwrap());
        }
        let fresh = Engine::default();
        let changed = frame(&engine, &edited);
        assert_ne!(before, changed);
        assert_eq!(changed, frame(&fresh, &open(&fresh, current)));
    }
    assert_eq!(before, frame(&engine, &base));
}

#[test]
fn moved_runtime_error_uses_current_utf8_byte_offset() {
    let source = r#"vela! 0.9; /*湖*/ svg! "0 0 64 64" {rect! 0 0 1 1; rect! 1 $missing 1 1;}"#;
    let engine = Engine::default();
    let base = open(&engine, source);
    let fail = |engine: &Engine, rev: &Revision| {
        engine
            .evaluate(
                rev,
                &Bindings::new(),
                Query::Frame(spec()),
                &CancelToken::default(),
            )
            .expect_err("unbound name")
    };
    for prefix in ["🌊", "湖🌊 海", "a"] {
        let moved = source.replace('湖', prefix);
        let edited = engine
            .revise(&base, vec![Patch::replace(FILE, &moved)])
            .unwrap();
        assert_eq!(edited.compile_stats().0["ir_statements_relocated"], 3);
        let e = fail(&engine, &edited);
        assert_eq!(e.code, "E_NAME");
        assert_eq!(e.origin, moved.find("missing").unwrap());
        let fresh = Engine::default();
        assert_eq!(e, fail(&fresh, &open(&fresh, &moved)));
    }
    assert_eq!(fail(&engine, &base).origin, source.find("missing").unwrap());
}

fn static_shapes(n: usize) -> String {
    let mut source = String::from("vela! 0.9; // 湖🌲\nsvg! \"0 0 64 64\" {\n");
    for i in 0..n {
        source.push_str(&format!("rect! {} {} 1 1 fill=#112233;\n", i % 64, i / 64));
    }
    source.push('}');
    source
}

#[test]
fn paged_local_edits_revisit_one_leaf_and_preserve_every_shifted_origin() {
    let engine = Engine::default();
    let mut rev = open(&engine, &static_shapes(259));
    let first = rev.clone();
    let initial = frame(&engine, &first);
    for (r, changes) in [
        (1, vec![(2, "$(1-0.25)"), (4, "$(.75)")]),
        (2, vec![(70, "$(.5)"), (200, "$(.25)")]),
        (1, vec![(132, "0.9")]),
    ] {
        let text = rev.source(FILE).unwrap();
        let patch = changes
            .iter()
            .map(|(row, s)| {
                let id = format!("rect! {} {} 1 ", row % 64, row / 64);
                let i = text.find(&id).unwrap() + id.len();
                Patch {
                    start: Some(i),
                    end: Some(i + 1),
                    ..Patch::replace(FILE, *s)
                }
            })
            .collect();
        rev = engine.revise(&rev, patch).unwrap();
        let s = &rev.compile_stats().0;
        assert_eq!(s["ir_pages_built"], r);
        assert_eq!(s["ir_pages_reused"], 5 - r);
        assert_eq!(s["ir_page_rows_visited"], 64 * r);
        assert_eq!(s["draw_pages_lowered"], r);
        assert_eq!(s["draw_pages_reused"], 5 - r);
        let current = rev.source(FILE).unwrap();
        let fresh = Engine::default();
        assert!(frame(&engine, &rev) == frame(&fresh, &open(&fresh, current)));
        let obs = engine
            .evaluate(
                &rev,
                &Bindings::new(),
                Query::Inspect(spec()),
                &CancelToken::default(),
            )
            .unwrap();
        let Product::Inspect(rows) = obs.product else {
            panic!()
        };
        assert_eq!(rows.len(), 259);
        let mut origins = rows.iter().map(|row| row.origin).collect::<Vec<_>>();
        origins.sort_unstable();
        assert_eq!(
            origins,
            current
                .match_indices("rect! ")
                .map(|(i, _)| i)
                .collect::<Vec<_>>()
        );
    }
    assert_eq!(initial, frame(&engine, &first));
}

#[test]
fn paged_edits_fall_back_for_scope_or_token_boundary_changes() {
    let engine = Engine::default();
    let text = static_shapes(129);
    let rev = open(&engine, &text);
    for new in [
        "rect! 3 0 1 1; circle! 3 0 .1;",
        "rect! 3 0 1 $(time+1);",
        "rect! 3 0 1 1; const a=2;",
    ] {
        let changed = text.replacen("rect! 3 0 1 1 fill=#112233;", new, 1);
        let next = engine
            .revise(&rev, vec![Patch::replace(FILE, &changed)])
            .unwrap();
        let cold = Engine::default();
        assert!(frame(&engine, &next) == frame(&cold, &open(&cold, &changed)));
    }
    let invalid = text.replacen("rect! 3 0 1 1 fill=#112233;", "rect! 3 0 1 $(;", 1);
    let err = engine
        .revise(&rev, vec![Patch::replace(FILE, &invalid)])
        .unwrap_err();
    let fresh = Engine::default()
        .open(FILE, Files::from([(FILE.into(), invalid.into())]))
        .unwrap_err();
    assert_eq!(
        (err.code, err.message, err.origin),
        (fresh.code, fresh.message, fresh.origin)
    );
}

#[test]
fn unused_parameters_do_not_invalidate_closed_siblings() {
    let text = static_shapes(8192).replace("svg", "params!(gain:ℝ[0,1]=0);svg");
    let engine = Engine::default();
    let base = open(&engine, &text);
    let spec = spec();
    let evaluate = |rev| {
        engine
            .evaluate(
                rev,
                &Bindings::new(),
                Query::Frame(spec.clone()),
                &CancelToken::default(),
            )
            .unwrap()
    };
    let before = evaluate(&base);
    let at = text.find("rect! 0 64 1 1").unwrap() + "rect! 0 64 1 ".len();
    let edited = engine
        .revise(
            &base,
            vec![Patch {
                start: Some(at),
                end: Some(at + 1),
                ..Patch::replace(FILE, "2")
            }],
        )
        .unwrap();
    let stats = &edited.compile_stats().0;
    assert_eq!(stats["draw_pages_lowered"], 1);
    assert_eq!(stats["ir_page_rows_visited"], 64);
    assert!(stats["frontend_parsed_bytes"] < 64);
    let after = evaluate(&edited);
    assert_eq!(stats["constant_rows"], 64);
    assert_eq!(after.stats.0["scene_nodes_evaluated"], 0);
    assert_eq!(after.stats.0["scene_nodes_skipped"], 8192);
    assert_eq!(after.stats.0["changed_rows"], 1);
    let (Product::Frame(a), Product::Frame(b)) = (before.product, after.product) else {
        panic!("expected frames")
    };
    // The edited object lies just outside the viewport.
    assert_eq!(a, b);
    assert_eq!(frame(&engine, &base), a);
}
