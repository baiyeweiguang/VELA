use crate::{Execution, Options};
use vela_stdlib::{binding::projection::frames, space3d::*};
fn scene() -> Scene {
    Scene {
        camera: Camera {
            eye: [0., 0., 10.],
            target: [0.; 3],
            up: [0., 1., 0.],
            near: 0.01,
            far: 1e9,
            at: 1,
        },
        lens: Lens {
            fx: 10.,
            fy: 10.,
            cx: 50.,
            cy: 50.,
            ortho: true,
        },
        digits: 6,
        ..Scene::default()
    }
}

const X: V3 = [1., 0., 0.];
const Y: V3 = [0., 1., 0.];
const ZERO: V3 = [0.; 3];

#[test]
fn panel_channel_order_survives_layer_sorting() {
    let source = r##"vela! 0.7;import * as d from "std:3d";svg! "0 0 100 100" {d.scene! camera=$({mode:"ortho",fx:10,fy:10}) {
        for(let i=0;i<8;i++){
            d.line! $({x1:-3,y1:i-4,z1:1,x2:3,y2:i-4,z2:1,stroke:"#abcdef","stroke-width":3});
            emit! $({kind:"rect",x:-3,y:i-4,z:0,width:6,height:.2,fill:"#fedcba"});
        }
    }}"##;
    let mut vm = Execution::new(Options {
        optimization: 1,
        ..Default::default()
    });
    let text = String::from_utf8(vm.compile(crate::Output::SVG, source).unwrap()).unwrap();
    assert!(
        text.contains(".v0{stroke:#abcdef;stroke-width:3}"),
        "{text}"
    );
    assert!(text.contains(".v1{fill:#fedcba;stroke:none}"), "{text}");
    assert!(text.find("class=\"v1\"") < text.find("class=\"v0\""));
}

#[test]
fn cancellation_can_interrupt_a_single_frame() {
    let mut scene = scene();
    scene.shapes = vec![
        Shape {
            kind: Kind::Mesh,
            vertices: vec![ZERO, X, Y].into(),
            faces: vec![(vec![0, 1, 2], Some(0))],
            ..Default::default()
        };
        500
    ];
    let mut vm = Execution::new(Options::default());
    let mut calls = 0;
    vm.budget.cancel = Some(Box::new(move || {
        calls += 1;
        Ok(calls == 3)
    }));
    let failure = frames::project(&mut vm, &scene).unwrap_err();
    assert_eq!(failure.code, "E_BUDGET");
    assert_eq!(failure.message, "Compilation canceled");
    assert!(vm.budget.steps > 0);
}

#[cfg(feature = "scene")]
#[test]
fn relocating_the_same_projection_reuses_numeric_buffers_and_budget() {
    use std::sync::Arc;
    let mut vm = Execution::new(Options::default());
    vm.binding.ports = Some(crate::scene::lower::Ports::new(16384));
    let mut s = scene();
    s.shapes.push(Shape {
        kind: Kind::Line,
        vertices: vec![ZERO, X].into(),
        paths: vec![vec![0, 1]],
        ..Shape::default()
    });
    let first = frames::project(&mut vm, &s).unwrap();
    let cost = (vm.budget.steps, vm.budget.allocated);
    s.shapes[0].at += 5;
    s.camera.at += 2;
    let second = frames::project(&mut vm, &s).unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(
        (vm.budget.steps, vm.budget.allocated),
        (cost.0 * 2, cost.1 * 2)
    );
    Arc::make_mut(&mut s.shapes[0].vertices)[1] = Y;
    let moved = frames::project(&mut vm, &s).unwrap();
    assert_ne!(first, moved);
}
