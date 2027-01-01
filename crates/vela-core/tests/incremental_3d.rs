//! The VM exposes fresh mutable model results. Only immutable snapshots may
//! survive across observations, so the reference path must agree byte for byte.
use std::sync::Arc;
use vela_core::{
    scene::{Bindings, CancelToken, Stats, Time},
    session::{Config, Engine, Files, Patch, Product, Query, Revision},
};

fn open(engine: &Engine, source: &str) -> Revision {
    engine
        .open(
            "main.vela",
            Files::from([("main.vela".into(), Arc::from(source))]),
        )
        .unwrap()
}
fn observe(engine: &Engine, r: &Revision, t: i64) -> (Arc<[u8]>, Stats) {
    let result = engine
        .evaluate(
            r,
            &Bindings::default(),
            Query::Svg(Time(t, 1)),
            &CancelToken::default(),
        )
        .unwrap();
    let Product::Svg(svg) = result.product else {
        panic!()
    };
    (svg, result.stats)
}
fn reference(source: &str, t: i64) -> Arc<[u8]> {
    let engine = Engine::new(Config {
        reference: true,
        ..Default::default()
    });
    let (image, stats) = observe(&engine, &open(&engine, source), t);
    assert!(!stats
        .0
        .keys()
        .any(|name| name.starts_with("space3d_") && name.ends_with("_hits")));
    image
}
fn hit(stats: &Stats, name: &str) {
    assert!(
        stats.0.get(name).is_some_and(|v| *v > 0),
        "{name} missing in {stats:?}"
    );
}

#[test]
fn moving_camera_and_material_edits_reuse_only_the_respective_inputs() {
    let src = r#"vela! 0.9;
        import {box,scene,mesh} from "std:3d";
        svg! "0 0 128 128" {
            scene! camera=$({eye:[0,0,10],fx:96,fy:96,orbit:time*15}) {
                mesh! $(box(4,2,1)) $({fill:'red'});
            }
        }"#;
    let engine = Engine::default();
    let a = open(&engine, src);
    let (initial, _) = observe(&engine, &a, 0);
    let (rotated, stats) = observe(&engine, &a, 1);
    assert_ne!(initial, rotated);
    assert_eq!(rotated, reference(src, 1));
    for key in [
        "space3d_model_hits",
        "space3d_topology_hits",
        "space3d_world_hits",
        "space3d_view_builds",
        "space3d_visibility_builds",
    ] {
        hit(&stats, key);
    }
    let edit = |text: &str| {
        let r = engine
            .revise(&a, vec![Patch::replace("main.vela", text.to_string())])
            .unwrap();
        let (svg, stats) = observe(&engine, &r, 1);
        assert_eq!(svg, reference(text, 1));
        assert_ne!(svg, rotated);
        stats
    };
    let style = edit(&src.replace("fill:'red'", "fill:'blue'"));
    hit(&style, "space3d_visibility_hits");
    hit(&style, "geometry_hits");
    let lens = edit(&src.replace("fx:96", "fx:75"));
    hit(&lens, "space3d_view_hits");
    hit(&lens, "space3d_visibility_builds");
    let model = edit(&src.replace("4,2,1", "3,2,1"));
    hit(&model, "space3d_topology_hits");
    hit(&model, "space3d_world_builds");
    assert_eq!(observe(&engine, &a, 1).0, rotated);
}

#[test]
fn mutating_a_mesh_does_not_change_a_shared_model_or_its_topology() {
    let src = r#"vela! 0.9;
        import {box,scene,mesh} from "std:3d";
        const a=box(2,2,2);
        for(let i=0;i<8;i++){a.vertices[i][0]-=time/4;}
        const b=box(2,2,2);
        svg! "0 0 80 80" {
            scene! camera=$({eye:[0,0,10],mode:"ortho",fx:8,fy:8}) {
                mesh! $a $({transform:"translate(-2 0 0)",stroke:"red"});
                mesh! $b $({transform:"translate(2 0 0)",stroke:"blue"});
            }
        }"#;
    let engine = Engine::default();
    let a = open(&engine, src);
    for t in [1, 2, 0] {
        let (svg, stats) = observe(&engine, &a, t);
        assert_eq!(svg, reference(src, t));
        hit(&stats, "space3d_model_hits");
        if t != 1 {
            hit(&stats, "space3d_view_hits");
        }
    }
}

#[test]
fn planetary_drive_preserves_the_fixed_ring_when_the_gears_turn() {
    let src = include_str!("../../../examples/3d/planetary-drive.vela");
    let engine = Engine::default();
    let r = open(&engine, src);
    let (first, _) = observe(&engine, &r, 0);
    let (second, stats) = observe(&engine, &r, 1);
    assert_ne!(first, second);
    assert_eq!(second, reference(src, 1));
    hit(&stats, "space3d_visibility_hits");
    hit(&stats, "space3d_visibility_builds");
    assert!(stats.0["space3d_topology_hits"] > 100);
}
