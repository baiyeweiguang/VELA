use serde_json::{json, Value};
use std::sync::Arc;
use vela_core::{scene::*, session::*};
const FILE: &str = "main.vela";
const SOURCE: &str = r#"vela! 0.9; svg! "0 0 64 64" { rect! 0 0 64 64 fill=#112233; }"#;
fn files(text: &str) -> Files {
    Files::from([(FILE.to_owned(), Arc::from(text))])
}
fn open(engine: &Engine) -> Revision {
    engine.open(FILE, files(SOURCE)).unwrap()
}
fn spec() -> FrameSpec {
    FrameSpec {
        at: Time(0, 1),
        viewport_px: [64, 64],
        roi_px: Some([8, 8, 16, 16]),
    }
}
fn eval(engine: &Engine, rev: &Revision, q: Query) -> Response {
    engine
        .evaluate(rev, &Bindings::new(), q, &CancelToken::default())
        .unwrap()
}
fn frame(response: &Response) -> &Frame {
    let Product::Frame(f) = &response.product else {
        panic!("Expected frame")
    };
    f
}
fn check(response: &Response, color: Color) {
    let frame = frame(response);
    assert_eq!(frame.pixels.len(), 16 * 16 * 4);
    assert_eq!(frame.origin_px, [8, 8]);
    assert!(frame.pixels.chunks_exact(4).all(|px| px == color));
}
fn engine(config: Config) -> Engine {
    Engine::new(config)
}

#[test]
fn revising_and_opening_the_same_inputs_preserve_project_identity() {
    let mut config = Config::default();
    config.options.seed = Some(17);
    let e = engine(config.clone());
    let base = open(&e);
    let next = SOURCE.replace("112233", "335577");
    let edited = e.revise(&base, vec![Patch::replace(FILE, &next)]).unwrap();
    assert_ne!(base.digest(), edited.digest());
    config.workers = 1;
    let fresh = engine(config.clone()).open(FILE, files(&next)).unwrap();
    assert_eq!(edited.digest(), fresh.digest());
    config.options.seed = Some(18);
    let other = engine(config).open(FILE, files(&next)).unwrap();
    assert_ne!(edited.digest(), other.digest());
}

#[test]
fn frozen_edits_do_not_leak_and_exact_inputs_share_storage() {
    let e = engine(Config::default());
    let root = open(&e);
    let first = eval(&e, &root, Query::Frame(spec()));
    check(&first, [17, 34, 51, 255]);
    let revision = e
        .revise(
            &root,
            vec![Patch::replace(FILE, SOURCE.replace("112233", "335577"))],
        )
        .unwrap();
    let changed = eval(&e, &revision, Query::Frame(spec()));
    check(&changed, [51, 85, 119, 255]);
    assert_eq!(changed.stats.0["geometry_instances_built"], 0);
    let equal = e
        .revise(&revision, vec![Patch::replace(FILE, SOURCE)])
        .unwrap();
    assert_ne!(root.id(), equal.id());
    let again = eval(
        &e,
        &equal,
        Query::Frame(FrameSpec {
            at: Time(7, 8),
            ..spec()
        }),
    );
    assert_eq!(again.revision, equal.id());
    assert_eq!(again.stats.0["product_hits"], 1);
    assert!(Arc::ptr_eq(&frame(&first).pixels, &frame(&again).pixels));
    check(&eval(&e, &root, Query::Frame(spec())), [17, 34, 51, 255]);
    let shifted = e
        .revise(
            &root,
            vec![Patch::replace(FILE, format!("// note\n{SOURCE}"))],
        )
        .unwrap();
    let observation = eval(&e, &shifted, Query::Inspect(spec()));
    let Product::Inspect(items) = observation.product else {
        panic!("Expected bounds")
    };
    assert_eq!(items[0].origin, SOURCE.find("rect").unwrap() + 8);
    assert!(!observation.stats.0.contains_key("tile_draws"));
    let Product::Verified(None) = eval(
        &e,
        &root,
        Query::Verify {
            spec: spec(),
            rgba: [17, 34, 51, 255],
        },
    )
    .product
    else {
        panic!("Expected proof")
    };
    let Product::Verified(Some(bad)) = eval(
        &e,
        &revision,
        Query::Verify {
            spec: spec(),
            rgba: [17, 34, 51, 255],
        },
    )
    .product
    else {
        panic!("Expected counterexample")
    };
    assert_eq!(bad.actual, [51, 85, 119, 255]);
    assert_eq!(bad.at_px, [8, 8]);
    assert_eq!(
        e.evaluate(
            &root,
            &Bindings::new(),
            Query::Frame(FrameSpec {
                roi_px: Some([60, 60, 16, 16]),
                ..spec()
            }),
            &CancelToken::default()
        )
        .unwrap_err()
        .code,
        "E_REGION"
    );
}

#[test]
fn byte_patch_is_atomic_and_released_versions_do_not_pin_sources() {
    let e = engine(Config::default());
    let rev = e.open(FILE, files(&format!("// 鱼\n{SOURCE}"))).unwrap();
    let edit = |a, b, s: &str| Patch {
        start: Some(a),
        end: Some(b),
        sha256: rev.file_digest(FILE),
        ..Patch::replace(FILE, s)
    };
    let changed = e
        .revise(&rev, vec![edit(3, 6, "海鸥"), edit(0, 0, " ")])
        .unwrap();
    assert!(changed.source(FILE).unwrap().starts_with(" // 海鸥"));
    let mut stale = edit(0, 0, " ");
    stale.sha256 = Some("bad".to_owned());
    for edits in [
        vec![edit(3, 5, "x")],
        vec![edit(3, 6, "x"), edit(0, 6, " ")],
        vec![stale],
        vec![Patch::replace("../x", "")],
        vec![Patch::replace(FILE, "")],
    ] {
        assert!(e.revise(&rev, edits).is_err());
        assert_eq!(e.resident().roots, 2);
    }
    let foreign = engine(Config::default());
    assert_eq!(
        foreign.revise(&rev, vec![]).unwrap_err().code,
        "E_REVISION_GONE"
    );
    drop(changed);
    let initial = e.resident().source_bytes;
    for i in 0..1000 {
        drop(
            e.revise(&rev, vec![Patch::replace("module.vela", format!("// {i}"))])
                .unwrap(),
        );
    }
    assert_eq!(e.resident().source_bytes, initial);
    assert_eq!(e.resident().roots, 1);
    drop(rev);
    assert_eq!(e.resident().source_bytes, 0);
    assert_eq!(e.resident().roots, 0);
}

#[test]
fn eviction_reference_and_low_budgets_preserve_semantics() {
    let e = engine(Config {
        cache_bytes: 0,
        ..Default::default()
    });
    let rev = open(&e);
    let first = eval(&e, &rev, Query::Frame(spec()));
    let second = eval(&e, &rev, Query::Frame(spec()));
    assert_eq!(frame(&first), frame(&second));
    assert_eq!(second.stats.0["scene_producers"], 1);
    assert_eq!(e.resident().cache_bytes, 0);
    let reference = engine(Config {
        reference: true,
        ..Default::default()
    });
    let rev = open(&reference);
    assert_eq!(
        frame(&first),
        frame(&eval(&reference, &rev, Query::Frame(spec())))
    );
    let tiny = engine(Config {
        source_bytes: 1,
        ..Default::default()
    });
    assert_eq!(
        tiny.open(FILE, files(SOURCE)).unwrap_err().code,
        "E_MEMORY_BUDGET"
    );
    let tiny = engine(Config {
        scratch_bytes: 100,
        ..Default::default()
    });
    assert_eq!(
        tiny.evaluate(
            &open(&tiny),
            &Bindings::new(),
            Query::Frame(spec()),
            &CancelToken::default()
        )
        .unwrap_err()
        .code,
        "E_MEMORY_BUDGET"
    );
    assert_eq!(tiny.resident().requests, 0);
}

#[test]
fn stdio_releases_while_observations_finish_once() {
    let e = engine(Config::default());
    let input=[
        json!({"v":1,"id":"a","op":"open","entry":FILE,"files":{(FILE):SOURCE}}),
        json!({"v":1,"id":"b","op":"revise","base":"r0","patch":[{"path":FILE,"replace":SOURCE.replace("112233","335577")}]}),
        json!({"v":1,"id":"c","op":"evaluate","rev":"r1","query":{"kind":"frame","at":[0,1],"viewport_px":[64,64],"roi_px":[8,8,16,16],"backend":"cpu","quality":"ordered"}}),
        json!({"v":1,"id":"d","op":"release","rev":"r1"}),
        json!({"v":1,"id":"e","op":"evaluate","rev":"r1","query":{"kind":"frame","viewport_px":[64,64]}}),
        json!({"v":1,"id":"f","op":"evaluate","rev":"r0","query":{"kind":"verify","viewport_px":[64,64],"rgba":[17,34,51,255]}}),
        json!({"v":1,"id":"g","op":"evaluate","rev":"r0","query":{"kind":"frame","viewport_px":[64,64],"quality":"draft"}}),
    ].map(|v|v.to_string()).join("\n");
    let mut out = Vec::new();
    serve(&e, input.as_bytes(), &mut out).unwrap();
    let mut messages: Vec<Value> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    messages.sort_by_key(|v| v["id"].as_str().unwrap().to_string());
    assert_eq!(messages.len(), 7);
    assert_eq!(messages[0]["rev"], "r0");
    assert_eq!(messages[1]["rev"], "r1");
    assert_eq!(messages[2]["rev"], "r1");
    assert_eq!(messages[2]["bytes"], 1024);
    assert_eq!(messages[3]["released"], true);
    assert_eq!(messages[4]["error"]["code"], "E_REVISION_GONE");
    assert_eq!(messages[5]["verification"], "proved");
    assert_eq!(messages[6]["error"]["code"], "E_UNSUPPORTED");
    assert_eq!(e.resident().roots, 0);
}

#[test]
fn warm_geometry_is_shared_by_one_hundred_independent_color_branches() {
    const WATER: &str = r##"vela! 0.9; svg! "0 0 430 10" {
        for(let i=0;i<430;i++){
            ellipse! $i 4 0.5 2 fill=#112233;
        }
        rect! 0 0 2 2 fill=#112233;
    }"##;
    let e = engine(Config::default());
    let base = e.open(FILE, files(WATER)).unwrap();
    let q = Query::Frame(FrameSpec {
        viewport_px: [430, 10],
        roi_px: Some([0, 0, 1, 1]),
        at: Time::default(),
    });
    let cold = eval(&e, &base, q.clone());
    assert_eq!(cold.stats.0["geometry_instances_built"], 431);
    assert_eq!(cold.stats.0["geometry_unique_bytes"], 13760 + 32);
    let handles: Vec<_> = (0u8..100)
        .map(|i| {
            let source = WATER.replace("#112233", &format!("#00{i:02x}ff"));
            let rev = e.revise(&base, vec![Patch::replace(FILE, source)]).unwrap();
            let e = e.clone();
            let q = q.clone();
            std::thread::spawn(move || (i, rev.id(), eval(&e, &rev, q)))
        })
        .collect();
    for handle in handles {
        let (i, id, response) = handle.join().unwrap();
        assert_eq!(response.revision, id);
        assert_eq!(frame(&response).pixels.as_ref(), [0, i, 255, 255]);
        assert_eq!(response.stats.0["geometry_instances_built"], 0);
        assert_eq!(response.stats.0["geometry_unique_bytes"], 0);
    }
    let resident = e.resident();
    assert_eq!(resident.roots, 1);
    assert_eq!(resident.scratch_bytes + resident.queued_scene_bytes, 0);
    assert_eq!(resident.jobs, 0);
}

#[test]
fn observation_admission_counts_isolated_layers_before_drawing() {
    // One 64x64 RGBA surface is 16 KiB. This budget allows an ordinary
    // frame and its copy, but cannot cover a third isolated surface.
    let e = engine(Config {
        scratch_bytes: 42 << 10,
        ..Default::default()
    });
    let rev = open(&e);
    check(&eval(&e, &rev, Query::Frame(spec())), [17, 34, 51, 255]);
    let child = e
        .revise(
            &rev,
            vec![Patch::replace(
                FILE,
                SOURCE.replace("fill=#112233", "fill=#112233 opacity=0.5"),
            )],
        )
        .unwrap();
    let error = e
        .evaluate(
            &child,
            &Bindings::new(),
            Query::Frame(spec()),
            &CancelToken::default(),
        )
        .unwrap_err();
    assert_eq!(error.code, "E_MEMORY_BUDGET");
    assert_eq!(
        e.resident().scratch_bytes + e.resident().queued_scene_bytes,
        0
    );
    assert!(matches!(
        eval(&e, &child, Query::Inspect(spec())).product,
        Product::Inspect(_)
    ));
}

#[test]
fn malformed_device_rectangles_are_region_errors_on_the_wire() {
    let e = engine(Config::default());
    let mut lines =
        vec![json!({"v":1,"id":"open","op":"open","entry":FILE,"files":{(FILE):SOURCE}})];
    for (i, roi) in [
        json!([-1, 0, 4, 4]),
        json!([0, 0, 4]),
        json!([0, 0, 4294967296u64, 4]),
        json!([0, 0, 4, 4, 4]),
        json!([0, 0, 0, 4]),
        json!([61, 61, 4, 4]),
    ]
    .into_iter()
    .enumerate()
    {
        lines.push(json!({"v":1,"id":i.to_string(),"op":"evaluate","rev":"r0",
            "query":{"kind":"frame","viewport_px":[64,64],"roi_px":roi}}));
    }
    let input = lines
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    let mut output = Vec::new();
    serve(&e, input.as_bytes(), &mut output).unwrap();
    let replies = String::from_utf8(output).unwrap();
    assert_eq!(replies.lines().count(), lines.len());
    for line in replies.lines().skip(1) {
        let response: Value = serde_json::from_str(line).unwrap();
        assert_eq!(response["error"]["code"], "E_REGION");
    }
}

#[test]
fn file_level_recurrences_execute_once_even_without_reuse() {
    for reuse in [false, true] {
        let engine = Engine::new(Config {
            reuse,
            ..Default::default()
        });
        let code = r#"vela! 0.9;
            let x=time,y=0;
            for(let i=0;i<700000;i++){x+=1;y-=1;}
            svg! "0 0 20 20" { for(let j=0;j<16;j++){circle! $(x+j) $y 1;} }"#;
        let rev = engine.open(FILE, files(code)).unwrap();
        for i in 0..2 {
            let response = engine
                .evaluate(
                    &rev,
                    &Bindings::new(),
                    Query::Frame(FrameSpec {
                        at: Time(i, 2),
                        viewport_px: [20, 20],
                        roi_px: None,
                    }),
                    &CancelToken::default(),
                )
                .unwrap();
            let steps = response.stats.0["numeric_loop_iterations"];
            assert!(steps <= 2 * 699999);
            if reuse && i == 1 {
                assert_eq!(steps, 699999);
            }
        }
    }
}
