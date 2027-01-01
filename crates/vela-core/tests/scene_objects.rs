use serde_json::{json, Value};
use std::sync::Arc;
use vela_core::{scene::*, session::*};

const SOURCE: &str = r##"vela! 0.9;
 duration! 2s;
 svg! "0 0 128 64" {
   g! id=rear transform="translate(10 15)" {
      circle! $(1+time*2) 2 3 fill=#112233 id=hub;
   }
   g! id=front transform="translate(50 15)" {
      circle! 1 2 3 id=hub;
   }
 }"##;

fn open(e: &Engine, src: &str) -> Revision {
    e.open("a.vela", Files::from([("a.vela".into(), Arc::from(src))]))
        .unwrap()
}
fn request(e: &Engine, r: &Revision, q: Value) -> Result<Response> {
    e.evaluate(
        r,
        &Bindings::new(),
        serde_json::from_value::<Observation>(q).unwrap().query()?,
        &CancelToken::default(),
    )
}
fn evidence(r: &Response) -> &Value {
    let Product::Object(o) = &r.product else {
        panic!()
    };
    o
}

#[test]
fn inspect_qualified_ids_and_verify_world_geometry_without_pixels_or_svg() {
    let e = Engine::default();
    let r = open(&e, SOURCE);
    let inspect = request(
        &e,
        &r,
        json!({"kind":"inspect","at":[1,2],"object":"@rear.hub"}),
    )
    .unwrap();
    let o = &evidence(&inspect)["object"];
    assert_eq!(o["id"], "rear--hub");
    assert_eq!(o["bounds"], json!([9., 14., 6., 6.]));
    assert_eq!(o["origin"], SOURCE.find("circle").unwrap());
    assert_eq!(inspect.stats.0["object_observations"], 1);
    for k in [
        "svg_serializations",
        "rasterized_pixels",
        "region_producers",
        "spatial_index_builds",
    ] {
        assert!(!inspect.stats.0.contains_key(k));
    }
    let mut q = json!({"kind":"verify","at":[1,2],"object":"rear.hub","expect":{"center":[12,17],"fill":[17,34,51,255],"kind":"circle"}});
    let ok = request(&e, &r, q.clone()).unwrap();
    assert_eq!(evidence(&ok)["proved"], true);
    assert_eq!(ok.stats.0["scene_hits"], 1);
    q["at"] = json!([1, 1]);
    let fail = request(&e, &r, q).unwrap();
    assert_eq!(
        evidence(&fail)["counterexample"],
        json!({"field":"center","expected":[12,17],"actual":[13.,17.]})
    );
    assert_eq!(fail.stats.0["binding_hits"], 1);
    assert!(fail.stats.0["material_hits"] > 0);
    assert_eq!(fail.stats.0["transform_hits"], 2);
    assert_eq!(fail.stats.0["geometry_hits"], 1);
    assert_eq!(fail.stats.0["geometry_instances_built"], 1);
}

#[test]
fn no_empty_proofs_implicit_centers_or_ambiguous_objects() {
    let e = Engine::default();
    let r = open(&e, SOURCE);
    for (q, code) in [
        (
            json!({"kind":"inspect","object":"hub"}),
            "E_OBJECT_AMBIGUOUS",
        ),
        (json!({"kind":"inspect","object":"ghost"}), "E_OBJECT"),
        (
            json!({"kind":"verify","object":"rear","expect":{"center":[0,0]}}),
            "E_UNSUPPORTED",
        ),
        (
            json!({"kind":"verify","object":"front.hub","expect":{}}),
            "E_INPUT",
        ),
        (
            json!({"kind":"verify","object":"front.hub","expect":{"bounds":[0]}}),
            "E_INPUT",
        ),
        (
            json!({"kind":"verify","object":"front.hub","rgba":[0,0,0,0]}),
            "E_PROTOCOL",
        ),
        (
            json!({"kind":"inspect","object":"front.hub","roi_px":[10,0,4,4]}),
            "E_PROTOCOL",
        ),
    ] {
        assert_eq!(request(&e, &r, q.clone()).unwrap_err().code, code, "{q}");
    }
}

#[test]
fn revised_path_paint_and_placement_are_independent() {
    let source = r##"vela! 0.9; svg! "0 0 64 64" {
        defs! { path! "M1 1 L5 1 L2 6 Z" id=flag; }
        use! href="#flag" x=10 y=12 fill=#ff0000 transform="scale(2)";
    }"##;
    let hot = Engine::default();
    let cold = Engine::new(Config {
        reference: true,
        ..Default::default()
    });
    let mut r = open(&hot, source);
    let q = Query::Frame(FrameSpec {
        at: Time::default(),
        viewport_px: [64, 64],
        roi_px: None,
    });
    let render = |e: &Engine, r: &Revision| {
        let resp = e
            .evaluate(r, &Bindings::new(), q.clone(), &CancelToken::default())
            .unwrap();
        let Product::Frame(f) = resp.product else {
            panic!()
        };
        (f.pixels, resp.stats.0)
    };
    let mut last = render(&hot, &r).0;
    let mut text = source.to_owned();
    for (from, to, miss) in [
        ("#ff0000", "#00ff00", "material_hits"),
        ("x=10", "x=12", "placement_hits"),
        ("L5", "L9", "geometry_hits"),
    ] {
        text = text.replace(from, to);
        r = hot
            .revise(&r, vec![Patch::replace("a.vela", text.clone())])
            .unwrap();
        let (pixels, counts) = render(&hot, &r);
        assert_eq!(pixels, render(&cold, &open(&cold, &text)).0);
        assert_ne!(pixels, last);
        last = pixels;
        for key in [
            "material_hits",
            "placement_hits",
            "geometry_hits",
            "transform_hits",
        ] {
            assert_eq!(counts.contains_key(key), key != miss, "{key}, {counts:?}");
        }
    }
}

#[test]
fn wav_products_share_exact_sample_blocks_and_never_require_a_frame() {
    let src = r#"vela! 0.9; import {pcm as toPCM} from "std:audio"; svg! { circle! $(Math.sin(time)) 0 1; sound! $(toPCM('2s',(s,n)=>[s/2,n/sampleRate/2],2)); }"#;
    let e = Engine::default();
    let r = open(&e, src);
    let render = |start, duration| {
        let resp = request(
            &e,
            &r,
            json!({"kind":"export","format":"wav","at":[start,48000],"duration":[duration,48000]}),
        )
        .unwrap();
        assert!(!resp.stats.0.contains_key("scene_producers"));
        let Product::Wav(w) = resp.product else {
            panic!()
        };
        assert_eq!(w.len(), 44 + duration as usize * 4);
        (w, resp.stats.0)
    };
    let (a, _) = render(0, 3072);
    let (b, stats) = render(1024, 3072);
    assert_eq!(a[44 + 4096..], b[44..44 + 8192]);
    assert_eq!(stats["audio_reused_frames"], 2048);
    assert_eq!(stats["audio_sampled_frames"], 1024);
    assert_eq!(render(1024, 3072).1["product_hits"], 1);
    assert_eq!(render(1024, 2048).0[44..], b[44..44 + 8192]);
    for (duration, code) in [
        ([0, 1], "E_TIME"),
        ([1, 0], "E_TIME"),
        ([i64::MAX, 1], "E_MEMORY_BUDGET"),
    ] {
        assert_eq!(
            request(
                &e,
                &r,
                json!({"kind":"export","format":"wav","duration":duration})
            )
            .unwrap_err()
            .code,
            code
        );
    }
}

#[test]
fn a_resolved_vector_layer_cannot_prove_the_wrappers_identity_matrix() {
    let e = Engine::default();
    let r = open(
        &e,
        r#"vela! 0.9; svg! "0 0 64 64" {text! 0 20 id=t opacity=.25 transform="translate(15 0)" {|hi|}}"#,
    );
    let info = request(&e, &r, json!({"kind":"inspect","object":"t"})).unwrap();
    assert_eq!(evidence(&info)["object"]["kind"], "vector");
    for field in [json!({"opacity":1}), json!({"transform":[1,0,0,1,0,0]})] {
        let r = request(&e, &r, json!({"kind":"verify","object":"t","expect":field})).unwrap_err();
        assert_eq!(r.code, "E_UNSUPPORTED");
        assert!(r.origin > 0);
    }
}
