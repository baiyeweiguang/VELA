//! Native observations of SVG effects through the public compiler API.
use vela_core::{
    scene::{output, SceneProgram, Stats, Time},
    Execution, Options, Output,
};

fn program(src: &str) -> SceneProgram {
    Execution::new(Options::default())
        .compile(Output::scene(Time::default()), src)
        .unwrap()
}

fn pixels(p: &SceneProgram, at: Time, size: [u32; 2], roi: Option<[u32; 4]>) -> Vec<u8> {
    p.frame(at, Some(size), roi, &mut Stats::default())
        .unwrap()
        .1
        .pixels
        .to_vec()
}

#[test]
fn internal_css_and_clipped_mask_keep_global_grid() {
    let p = program(
        r##"vela! 0.9;
        svg! "0 0 512 16" {
            defs! {
                style! {|.ink { fill: #ff6600 }|}
                mask! id=cut {rect! 0 0 266 16 fill=white;}
                clipPath! id=bands {rect! 0 2 512 4;rect! 0 10 512 4;}
            }
            rect! 0 0 512 16 class=ink mask="url(#cut)" clip-path="url(#bands)";
        }"##,
    );
    let t = Time::default();
    let mut stats = Stats::default();
    let part = p
        .frame(t, None, Some([250, 3, 24, 1]), &mut stats)
        .unwrap()
        .1;
    assert_eq!(&part.pixels[..64], &[255, 102, 0, 255].repeat(16));
    assert_eq!(&part.pixels[64..], &[0; 32]);
    let full = p.frame(t, None, None, &mut stats).unwrap().1;
    assert_eq!(stats.0["tile_hits"], 2);
    assert_eq!(stats.0["vector_passes"], 2);
    assert_eq!(
        &part.pixels[..],
        &full.pixels[(3 * 512 + 250) * 4..(3 * 512 + 274) * 4]
    );
    assert_eq!(&full.pixels[(7 * 512) * 4..(7 * 512 + 512) * 4], &[0; 2048]);
    let other = pixels(&p, t, [1024, 32], Some([500, 6, 48, 1]));
    assert_eq!(&other[..128], &[255, 102, 0, 255].repeat(32));
    assert_eq!(&other[128..], &[0; 64]);
}

#[test]
fn spatial_filters_keep_offscreen_contributions_and_dont_repeat_per_tile() {
    let p = program(
        r##"vela! 0.9; svg! "0 0 1024 24" {
        defs! {filter! id=shift filterUnits=userSpaceOnUse x=0 y=0 width=1024 height=24 {
            feGaussianBlur! in=SourceGraphic stdDeviation=2;
            feOffset! dx=810 dy=0;
        }}
        rect! 8 0 8 24 fill=red filter="url(#shift)";
    }"##,
    );
    let t = Time::default();
    let mut stats = Stats::default();
    let sub = p
        .frame(t, None, Some([810, 8, 24, 1]), &mut stats)
        .unwrap()
        .1;
    let result = p.frame(t, None, None, &mut stats).unwrap().1;
    assert_eq!(stats.0["vector_passes"], 1);
    assert_eq!(stats.0["computed_pixels"], 1024 * 24);
    assert!(sub.pixels[12 * 4] > 200 && sub.pixels[12 * 4] < 255);
    assert_eq!(
        &sub.pixels[..],
        &result.pixels[(8 * 1024 + 810) * 4..(8 * 1024 + 834) * 4]
    );
    assert_eq!(
        p.frame(t, Some([32768, 32768]), Some([0, 0, 1, 1]), &mut stats)
            .unwrap_err()
            .code,
        "E_MEMORY_BUDGET"
    );
}

#[test]
fn image_bitmap_and_static_snapshot() {
    let src = r##"vela! 0.9; svg! "0 0 24 24" {
        image! 0 0 24 24 href="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    }"##;
    let p = program(src);
    let frame = pixels(&p, Time::default(), [24, 24], None);
    assert_eq!(
        &frame[(12 * 24 + 12) * 4..(12 * 24 + 13) * 4],
        &[0, 0, 0, 255]
    );
    let scene = p
        .instantiate(Time::default(), &mut Stats::default())
        .unwrap();
    assert!(output::svg(&scene)
        .unwrap()
        .contains("data:image/png;base64,"));
}

#[test]
fn text_is_shaped_before_observation() {
    let p = program(
        r##"vela! 0.9; svg! "0 0 128 48" {
        text! 4 30 font-size=24 font-family=sans-serif fill="#345678" {|VELA|}
    }"##,
    );
    let frame = pixels(&p, Time::default(), [128, 48], None);
    assert!(frame.chunks_exact(4).filter(|v| v[3] != 0).count() > 64);
}

#[test]
fn vector_document_and_numeric_tracks_share_clock() {
    let p = program(
        r###"vela! 0.9; raw-svg! """<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 128 48"><rect x="0" y="0" width="16" height="16" style="fill: red"><animate attributeName="x" from="0" to="64" dur="2s" fill="freeze"/></rect><circle cx="32" cy="32" r="12" fill="blue"><animate attributeName="fill" from="red" to="blue" dur="2s" fill="freeze"/></circle></svg>""";"###,
    );
    let t = Time(1, 1);
    let frame = pixels(&p, t, [128, 48], None);
    assert_eq!(&frame[32 * 4..33 * 4], &[255, 0, 0, 255]);
    assert_eq!(
        &frame[(32 * 128 + 32) * 4..(32 * 128 + 33) * 4],
        &[128, 0, 128, 255]
    );
    let pose = output::svg(&p.instantiate(t, &mut Stats::default()).unwrap()).unwrap();
    assert!(!pose.contains("animate"));
    assert!(pose.contains("x=\"32\""));
    let frozen = pixels(&p, Time(9, 1), [128, 48], None);
    assert_eq!(&frozen[64 * 4..65 * 4], &[255, 0, 0, 255]);
    assert_eq!(pixels(&p, t, [128, 48], None), frame);
}

#[test]
fn outside_resources_and_active_content_are_rejected_at_the_source() {
    for (element, name) in [
        (
            r#"image! 0 0 2 2 href="file:///tmp/not-loaded.png";"#,
            "image",
        ),
        (
            r#"image! 0 0 2 2 href="https://example.org/not-loaded.png";"#,
            "image",
        ),
        ("g! {script! {|void 0|}}", "script"),
        ("foreignObject! 0 0 1 1;", "foreignObject"),
        ("style! {|@keyframes spin {}|}", "style"),
        ("rect! 0 0 1 1 onclick=ignored;", "rect"),
    ] {
        let src = format!("vela! 0.9; svg! \"0 0 8 8\" {{ {element} }}");
        let e = Execution::new(Options::default())
            .compile(Output::scene(Time::default()), &src)
            .err()
            .unwrap();
        assert_eq!(e.code, "E_UNSUPPORTED", "{e}");
        assert_eq!(e.at, src.find(name).unwrap(), "{e}");
    }
}

#[test]
fn existing_projection_assets_can_use_patterns_and_shared_animated_clips() {
    let p = program(include_str!("../../../examples/filter.vela"));
    let image = pixels(&p, Time::default(), [300, 150], None);
    assert!(image.chunks_exact(4).any(|v| v[1] > 100));
    let p = program(include_str!("../../../examples/blink.vela"));
    assert_ne!(
        pixels(&p, Time::default(), [180, 120], None),
        pixels(&p, Time(3, 2), [180, 120], None)
    );
}

#[test]
fn motion_paths_use_arc_length_orientation_and_existing_transforms() {
    let p = program(
        r###"vela! 0.9; raw-svg! """<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><defs><path d="M8 6 H18 V36" id="route"/></defs><rect x="0" y="-2" width="8" height="4" transform="translate(10 0)" fill="red"><animateMotion dur="2s" rotate="auto" fill="freeze"><mpath href="#route"/></animateMotion></rect><circle cx="0" cy="0" r="4" fill="blue"><animateMotion path="M4 56 H60" dur="2s" begin="-1s" repeatCount="indefinite"/></circle></svg>""";"###,
    );
    let pixel = |t, x, y| pixels(&p, t, [64, 64], Some([x, y, 1, 1]));
    assert_eq!(pixel(Time::default(), 32, 56), [0, 0, 255, 255]);
    assert_eq!(pixel(Time(1, 1), 28, 22), [255, 0, 0, 255]);
    assert_eq!(pixel(Time(1, 1), 34, 16), [0; 4]);
    assert_eq!(pixel(Time(8, 1), 28, 42), [255, 0, 0, 255]);
    assert_eq!(pixel(Time(8, 1), 32, 56), [0, 0, 255, 255]);
}

#[test]
fn set_uses_syncbase_clocks_and_does_not_imply_clicks() {
    let p = program(
        r###"vela! 0.9; raw-svg! """<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect x="0" y="0" width="4" height="4" id="button"><animate attributeName="opacity" id="pulse" from="0" to="1" dur="1s" repeatCount="2"/></rect><circle cx="8" cy="8" r="4" fill="blue"><set attributeName="fill" to="red" begin="pulse.end+0.25s" dur="1s"/><set attributeName="fill" to="white" begin="button.click" dur="5s"/></circle></svg>""";"###,
    );
    let center = |n| pixels(&p, Time(n, 4), [16, 16], Some([8, 8, 1, 1]));
    assert_eq!(center(8), [0, 0, 255, 255]);
    assert_eq!(center(9), [255, 0, 0, 255]);
    assert_eq!(center(13), [0, 0, 255, 255]);
    let p = program(include_str!("../../../examples/motion.vela"));
    let frame = pixels(&p, Time(1, 2), [360, 220], None);
    assert!(frame.chunks_exact(4).any(|v| v == [225, 29, 72, 255]));
}

#[test]
fn non_uniform_scales_keep_pen_width_and_discrete_visibility() {
    let p = program(
        r###"vela! 0.9; raw-svg! """<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48"><g transform="translate(4 8)"><g transform="scale(2 4)"><line x1="2" y1="4" x2="16" y2="4" stroke="red" stroke-width="2" vector-effect="non-scaling-stroke"><animate attributeName="display" values="inline;none" calcMode="discrete" dur="1s"/></line><circle cx="10" cy="4" r="1" stroke="blue" fill="none" stroke-width="2" vector-effect="non-scaling-stroke"><animate attributeName="r" from="1" to="3" dur="1s"/></circle></g></g></svg>""";"###,
    );
    let column = |time| pixels(&p, time, [48, 48], Some([12, 22, 1, 4]));
    assert_eq!(
        column(Time::default()),
        [0, 0, 0, 0, 255, 0, 0, 255, 255, 0, 0, 255, 0, 0, 0, 0]
    );
    assert_eq!(column(Time(1, 2)), [0; 16]);
    assert_eq!(
        pixels(&p, Time(1, 2), [48, 48], Some([24, 16, 1, 1])),
        [0, 0, 255, 255]
    );
}

#[test]
fn gradients_and_markers_resolve_in_their_own_coordinates() {
    let p = program(
        r##"vela! 0.9; svg! "0 0 64 24" {
            defs! {
                linearGradient! id=ink {stop! 0 stop-color=red;stop! 1 stop-color=blue;}
                marker! id=dot markerWidth=8 markerHeight=8 refX=4 refY=4 {
                    circle! 4 4 4 fill=lime;
                }
            }
            path! "M0 0 H64 V12 H0Z" fill="url(#ink)";
            line! 10 18 50 18 stroke=black marker-end="url(#dot)";
        }"##,
    );
    let pixel = |x, y| pixels(&p, Time::default(), [64, 24], Some([x, y, 1, 1]));
    assert!(pixel(4, 4)[0] > 224);
    assert!(pixel(60, 4)[2] > 224);
    assert_eq!(pixel(50, 18), [0, 255, 0, 255]);
}

#[test]
fn bad_embedded_data_is_reported_at_the_image() {
    let src = r#"vela! 0.9; svg! { image! 0 0 8 8 href="data:image/png;base64,????"; }"#;
    let err = Execution::new(Options::default())
        .compile(Output::scene(Time::default()), src)
        .err()
        .unwrap();
    assert_eq!(err.code, "E_IMAGE_FORMAT");
    assert_eq!(err.at, src.find("image").unwrap());
}

#[test]
fn raw_svg_is_parsed_only_for_observation_and_obeys_the_same_resource_policy() {
    let markup = r#"<svg width="16" height="8"><style>rect{fill:red}</style><rect width="8" height="8"><animate attributeName="x" from="0" to="8" dur="1s" fill="freeze"/></rect></svg>"#;
    let source = format!(
        "vela! 0.9; raw-svg! {};",
        serde_json::to_string(markup).unwrap()
    );
    assert_eq!(
        Execution::new(Options::default())
            .compile(Output::SVG, &source)
            .unwrap(),
        markup.as_bytes()
    );
    let p = program(&source);
    for (second, x) in [(0, 0), (1, 8)] {
        assert_eq!(
            pixels(&p, Time(second, 1), [16, 8], Some([x, 0, 1, 1])),
            [255, 0, 0, 255]
        );
    }
    for bad in [
        "<svg><script/></svg>",
        "<svg><image href='file.png'/></svg>",
        "<!DOCTYPE svg><svg/>",
    ] {
        let src = format!(
            "vela! 0.9; raw-svg! {};",
            serde_json::to_string(bad).unwrap()
        );
        let err = Execution::new(Options::default())
            .compile(Output::scene(Time(0, 1)), &src)
            .err()
            .unwrap();
        assert_eq!(err.code, "E_UNSUPPORTED");
        assert_eq!(err.at, src.find("raw-svg!").unwrap());
    }
}

#[test]
fn local_effect_preserves_identity_resources_paint_order_and_numeric_neighbors() {
    use vela_core::{
        render::raster::{self, RenderCache},
        scene::{CancelToken, FrameSpec, NodeKind},
    };
    let src = r##"vela! 0.9; svg! "0 0 768 32" {
        defs! {
            rect! id=hole width=8 height=8 fill=white;
            mask! id=window maskUnits=userSpaceOnUse x=0 y=0 width=20 height=20 {
                use! href="#hole" x=4 y=4;
            }
            linearGradient! id=shade {
                stop! 0 stop-color=red;
                stop! 1 stop-color=blue;
            }
        }
        rect! 0 0 "100%" "100%" id=background fill="url(#shade)";
        g! transform="translate(300 8)" fill=lime {
            rect! 0 0 20 20 id=masked mask="url(#window)";
            rect! 6 6 4 4 id=over fill=blue;
        }
        g! transform="translate(600 8)" fill=lime {
            rect! 0 0 20 20 id=second mask="url(#window)";
        }
    }"##;
    let p = program(src);
    let t = Time::default();
    let scene = p.instantiate(t, &mut Stats::default()).unwrap();
    let cancel = CancelToken::default();
    let mut query = FrameSpec {
        at: t,
        viewport_px: [768, 32],
        roi_px: Some([0, 0, 8, 8]),
    };
    let cache = RenderCache::default();
    let mut stats = Stats::default();
    let left = raster::render(&scene, &query, &cache, &cancel, &mut stats).unwrap();
    assert!(left.pixels[0] > 250);
    assert!(!stats.0.contains_key("vector_passes"));
    let NodeKind::Group(nodes) = &scene.nodes[0].kind else {
        panic!()
    };
    assert!(matches!(nodes[0].kind, NodeKind::Draw { .. }));
    query.roi_px = Some([304, 12, 8, 8]);
    let candidates = raster::inspect(&scene, &query, &cancel).unwrap();
    assert_eq!(
        candidates
            .iter()
            .map(|c| c.id.as_deref().unwrap())
            .collect::<Vec<_>>(),
        ["background", "masked", "over"]
    );
    assert_eq!(candidates[1].origin, src.find("rect! 0 0 20").unwrap());
    assert_eq!(candidates[1].transform_px.unwrap()[4..], [300., 8.]);
    let roi = raster::render(&scene, &query, &cache, &cancel, &mut stats).unwrap();
    assert_eq!(&roi.pixels[..4], &[0, 255, 0, 255]);
    assert_eq!(&roi.pixels[72..76], &[0, 0, 255, 255]);
    let oracle = raster::reference(&scene, &query, &cancel, &mut Stats::default()).unwrap();
    assert_eq!(roi.pixels, oracle.pixels);
    let svg = output::svg(&scene).unwrap();
    let exported = program(&format!(
        "vela! 0.9; raw-svg! {};",
        serde_json::to_string(&svg).unwrap()
    ));
    assert_eq!(
        pixels(&exported, t, [768, 32], None),
        pixels(&p, t, [768, 32], None)
    );
}

#[test]
fn isolated_filter_reads_offscreen_inputs_once_and_keeps_other_tiles_local() {
    let p = program(
        r##"vela! 0.9; svg! "0 0 1024 24" {
        defs! {filter! id=shift filterUnits=userSpaceOnUse x=0 y=0 width=600 height=24 {
            feOffset! dx=510 dy=0;
        }}
        rect! 0 0 1024 24 fill=blue;
        g! opacity=.5 {
            rect! 0 0 12 24 fill=red filter="url(#shift)";
        }
    }"##,
    );
    let t = Time::default();
    let mut stats = Stats::default();
    let at = |roi, stats: &mut Stats| p.frame(t, None, Some(roi), stats).unwrap().1;
    assert_eq!(
        &at([900, 0, 1, 1], &mut stats).pixels[..],
        &[0, 0, 255, 255]
    );
    assert!(!stats.0.contains_key("vector_passes"));
    assert_eq!(stats.0["computed_pixels"], 256 * 24);
    let roi = at([504, 8, 24, 1], &mut stats);
    assert_eq!(stats.0["vector_passes"], 1);
    assert_eq!(stats.0["effect_hits"], 1);
    assert!(roi.pixels[40] > 120 && roi.pixels[42] > 120);
    let full = p.frame(t, None, None, &mut stats).unwrap().1;
    assert_eq!(stats.0["vector_passes"], 1);
    assert_eq!(
        &roi.pixels[..],
        &full.pixels[(8 * 1024 + 504) * 4..(8 * 1024 + 528) * 4]
    );
}

#[test]
fn hidden_descendants_compete_with_visible_object_names_but_definitions_do_not() {
    use vela_core::scene::CancelToken;
    let p = program(
        r##"vela! 0.9; svg! "0 0 64 64" {
        defs! { mask! id=window {rect! 0 0 64 64 id=asset fill=white;} }
        g! id=left {
            circle! 6 6 2 id=dot;
            circle! 8 8 2 id=exact;
            circle! 8 10 2 id=asset;
        }
        g! id=right mask="url(#window)" {
            circle! 26 6 2 id=dot;
        }
        g! mask="url(#window)" {
            circle! 36 6 2 id=exact;
        }
    }"##,
    );
    let scene = p
        .instantiate(Time::default(), &mut Stats::default())
        .unwrap();
    let lookup = |name| scene.object(name, &CancelToken::default());
    assert_eq!(lookup("dot").unwrap_err().code, "E_OBJECT_AMBIGUOUS");
    assert_eq!(lookup("right.dot").unwrap_err().code, "E_UNSUPPORTED");
    assert_eq!(lookup("exact").unwrap_err().code, "E_UNSUPPORTED");
    assert_eq!(lookup("left.dot").unwrap()["kind"], "circle");
    assert_eq!(lookup("asset").unwrap()["id"], "left--asset");
}

#[test]
fn measured_rect_matches_translated_large_coordinate_raster_anchor() {
    use vela_core::scene::CancelToken;
    let p = program(
        r##"vela! 0.9; svg! "0 0 64 64" {
        rect! 10000000000000000 0 1 1 id=dot transform="translate(-10000000000000000 0)";
    }"##,
    );
    let scene = p
        .instantiate(Time::default(), &mut Stats::default())
        .unwrap();
    let dot = scene.object("dot", &CancelToken::default()).unwrap();
    assert_eq!(dot["center"], serde_json::json!([0.5, 0.5]));
    assert_eq!(dot["bounds"], serde_json::json!([0., 0., 1., 1.]));
}
