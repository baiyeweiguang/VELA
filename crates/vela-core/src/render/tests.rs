use super::*;
use crate::{Options, Vm};
use workers::{render, FramePool};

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

fn budget(steps: usize) -> Budget<'static> {
    Budget::new(
        Limits {
            steps,
            allocation: 500_000_000,
            string: 1_000_000,
        },
        11,
        31,
        || false,
    )
}

#[test]
fn budget_errors_follow_the_authored_clock_across_workers() {
    let mut scene = scene();
    scene.orbit = Some(Orbit {
        angle: 360.,
        rotations: (1..=64)
            .map(|i| pose::rotation(360. * i as f64 / 64.))
            .collect(),
    });
    scene.shapes = (0..160)
        .map(|i| Shape {
            vertices: vec![[-2., i as f64, 0.], [2., i as f64, 0.]],
            paths: vec![vec![0, 1]],
            kind: Kind::Line,
            simple_stroke: true,
            at: 2 + i,
            ..Default::default()
        })
        .collect();
    let pool = FramePool::new(4).unwrap();
    let mut full = budget(10_000_000);
    let result = render(&scene, &mut full, Some(&pool)).unwrap();
    assert_eq!(result.frame_refs.last(), Some(&0));
    assert_eq!(result.frames.len(), 64);
    assert!(result.parallel_frames > 0);
    let mut serial = budget(full.steps * 2 / 3);
    let mut parallel = budget(full.steps * 2 / 3);
    let first = render(&scene, &mut serial, None).unwrap_err();
    let second = render(&scene, &mut parallel, Some(&pool)).unwrap_err();
    assert_eq!(first.metric, second.metric);
    assert_eq!(first.at, second.at);
    assert_eq!(serial.frame, parallel.frame);
    assert!(serial.frame > 0);
    assert_eq!(
        (serial.steps, serial.allocated),
        (parallel.steps, parallel.allocated)
    );
}

#[test]
fn oval_fallback_is_keyed_by_shape_even_at_a_shared_macro_offset() {
    let mut scene = scene();
    for x in [-2., 2.] {
        scene.shapes.push(Shape {
            at: 11,
            kind: Kind::Circle,
            oval: Some(Oval {
                center: [x, 0., 0.],
                a: [1., 0., 0.],
                b: [0., 1., 0.],
            }),
            paths: vec![(0..=64).map(|j| j % 64).collect()],
            ..Default::default()
        });
    }
    let result = render(&scene, &mut budget(100_000), None).unwrap();
    let entries = &result.frames[0].entries;
    assert_eq!(entries.len(), 2);
    assert_ne!(entries[0].payload, entries[1].payload);
}

#[test]
fn mesh_contours_preserve_uv_seams_as_internal_edges() {
    let mut scene = scene();
    scene.shapes.push(Shape {
        vertices: vec![
            [-1., -1., 0.],
            [1., -1., 0.],
            [1., 1., 0.],
            [-1., -1., 0.],
            [1., 1., 0.],
            [-1., 1., 0.],
        ],
        paths: vec![
            vec![0, 1],
            vec![1, 2],
            vec![2, 0],
            vec![3, 4],
            vec![4, 5],
            vec![5, 3],
        ],
        faces: vec![(vec![0, 1, 2], Some(0)), (vec![3, 4, 5], Some(0))],
        kind: Kind::Mesh,
        simple_stroke: true,
        contours: Contours {
            border: true,
            textured: true,
            ..Default::default()
        },
        ..Default::default()
    });
    let result = render(&scene, &mut budget(100_000), None).unwrap();
    let entries = &result.frames[0].entries;
    assert_eq!(entries.len(), 2);
    let Payload::Path(stroke) = &entries[1].payload else {
        panic!()
    };
    assert_eq!(stroke.matches('L').count(), 4);
    let Payload::Path(fill) = &entries[0].payload else {
        panic!()
    };
    assert_eq!(fill.matches('L').count(), 3);
}

#[test]
fn moving_occluder_inserts_cuts_without_resampling_authored_callbacks() {
    let mut vm = Vm::new(Options::default());
    let mut scene = scene();
    scene.dynamic = true;
    scene.orbit = Some(Orbit {
        angle: 0.,
        rotations: vec![(0., 1.); 2],
    });
    scene.shapes.push(Shape {
        kind: Kind::Line,
        vertices: vec![[-2., 0., 0.], [2., 0., 0.]],
        paths: vec![vec![0, 1]],
        simple_stroke: true,
        ..Default::default()
    });
    scene.shapes.push(Shape {
        kind: Kind::Rect,
        vertices: vec![
            [-0.5, -1., 1.],
            [0.5, -1., 1.],
            [0.5, 1., 1.],
            [-0.5, 1., 1.],
        ],
        faces: vec![(vec![0, 1, 2, 3], Some(0))],
        motion: Some(0),
        ..Default::default()
    });
    scene.motions.push(Motion { shape: 1, track: 0 });
    scene.transforms.push(
        [-4., 0., 4.]
            .map(|x| [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [x, 0., 0.]])
            .to_vec(),
    );
    let clock = Clock {
        duration: "1s".into(),
        samples: 2,
        repeat: "indefinite".into(),
        ..Default::default()
    };
    let nodes = draw(
        &mut vm,
        &scene,
        &[ShapeStyle::default(), ShapeStyle::default()],
        &[vec!["navy".into()]],
        Some(&clock),
        &Schedule::default(),
    )
    .unwrap();
    let anim = &nodes.last().unwrap().children[0];
    let times = anim.attrs["keyTimes"].split(';').collect::<Vec<_>>();
    assert!(times.len() > 3 && times.windows(2).any(|w| w[0] == w[1]));
    assert_eq!(times.len(), anim.attrs["values"].split(';').count());
}

mod angles;
mod contacts;
mod motion;

const X: V3 = [1., 0., 0.];
const Y: V3 = [0., 1., 0.];
const Z: V3 = [0., 0., 1.];
const ZERO: V3 = [0.; 3];
const IDENTITY: Matrix = [X, Y, Z, ZERO];

#[test]
fn panel_channel_order_survives_layer_sorting() {
    let source = r##"!vela 0.7;svg "0 0 100 100" {!space3d mode=ortho fx=10 fy=10 {
        for(let i=0;i<8;i++){
            line -3 $(i-4) 1 3 $(i-4) 1 stroke=#abcdef stroke-width=3;
            rect -3 $(i-4) 0 6 .2 fill=#fedcba;
        }
    }}"##;
    let mut vm = Vm::new(Options {
        optimization: 1,
        ..Default::default()
    });
    let text = String::from_utf8(vm.compile(source).unwrap()).unwrap();
    assert!(
        text.contains(".v0{stroke:#abcdef;stroke-width:3}"),
        "{text}"
    );
    assert!(text.contains(".v1{fill:#fedcba;stroke:none}"), "{text}");
    assert!(text.find("class=\"v1\"") < text.find("class=\"v0\""));
}

#[test]
fn repeated_times_split_only_the_safe_encoding_runs() {
    let values = [
        "M100 100L190 100L190 150Z",
        "M130 100L220 100L220 150Z",
        "M0 0",
        "M0 0",
        "M110 110L110 130",
        "M120 140L120 160",
    ];
    let times = vec![0., 0.3, 0.3, 0.48, 0.48, 1.];
    for optimization in [1, 2] {
        let mut vm = Vm::new(Options {
            optimization,
            ..Default::default()
        });
        let mut encode = |values: &[&str], times: Vec<f64>| {
            let clock = Clock {
                samples: values.len() - 1,
                times,
                ..Default::default()
            };
            encoding::optimize(
                &mut vm,
                0,
                "d",
                &clock,
                values.iter().map(|s| s.to_string()).collect(),
                true,
            )
            .unwrap()
        };
        let encoded = encode(&values, times.clone());
        assert_eq!(
            encoded.times.unwrap(),
            ["0", "0.3", "0.3", "0.48", "0.48", "1"]
        );
        assert!(!encoded.discrete);
        assert_eq!(
            encoded.values,
            [
                "M100 100h90v50Z",
                "M130 100h90v50Z",
                "M0 0",
                "M0 0",
                "M110 110v20",
                "M120 140v20"
            ]
        );
        let unsafe_change = encode(&values[..3], vec![0., 0.3, 1.]);
        assert_eq!(unsafe_change.values, values[..3]);
        let arc = "M1 1A2 2 0 0 1 3 3";
        let mixed = encode(&[values[0], values[1], arc, arc], vec![0., 0.3, 0.3, 1.]);
        assert_eq!(
            mixed.values,
            ["M100 100h90v50Z", "M130 100h90v50Z", arc, arc]
        );
    }
}

#[test]
fn closed_orbit_reuses_the_first_frame_only_without_motion() {
    let mut scene = scene();
    scene.orbit = Some(Orbit {
        angle: 360.,
        rotations: [90., 180., 270., 360.].map(pose::rotation).to_vec(),
    });
    scene.shapes.push(Shape {
        vertices: vec![ZERO, X],
        paths: vec![vec![0, 1]],
        simple_stroke: true,
        ..Default::default()
    });
    let a = render(&scene, &mut budget(100000), None).unwrap();
    assert_eq!(a.frames.len(), 4);
    assert_eq!(a.frame_refs, [0, 1, 2, 3, 0]);
    assert!(!a.frames[0].entries.is_empty());
    scene.dynamic = true;
    scene.transforms = vec![vec![IDENTITY; 5]];
    scene.shapes[0].motion = Some(0);
    scene.motions = vec![Motion { shape: 0, track: 0 }];
    let b = render(&scene, &mut budget(100000), None).unwrap();
    assert_eq!(b.frames.len(), 5);
    assert_eq!(b.frame_refs, [0, 1, 2, 3, 4]);
}

#[test]
fn static_topology_is_built_once_for_all_frames() {
    let overhead = |n| {
        let mut scene = scene();
        scene.orbit = Some(Orbit {
            angle: 0.,
            rotations: vec![(0., 1.); n],
        });
        scene.shapes.push(Shape {
            kind: Kind::Mesh,
            vertices: vec![ZERO, X, Y],
            paths: vec![vec![0, 1]],
            faces: vec![(vec![0, 1, 2], None)],
            simple_stroke: true,
            ..Default::default()
        });
        let mut base = budget(100000);
        let a = render(&scene, &mut base, None).unwrap();
        scene.shapes[0].contours.border = true;
        let mut extra = budget(100000);
        let b = render(&scene, &mut extra, None).unwrap();
        assert_eq!(a.frames, b.frames);
        assert_eq!(b.frames.len(), n);
        (extra.steps - base.steps, extra.allocated - base.allocated)
    };
    let short = overhead(2);
    assert!(short.0 > 0 && short.1 > 0);
    assert_eq!(short, overhead(32));
}

#[test]
fn late_oval_fallback_and_frame_failures_commit_in_order() {
    let mut scene = scene();
    scene.dynamic = true;
    scene.orbit = Some(Orbit {
        angle: 180.,
        rotations: (1..=128)
            .map(|i| pose::rotation(180. * i as f64 / 128.))
            .collect(),
    });
    scene.shapes.push(Shape {
        kind: Kind::Circle,
        oval: Some(Oval {
            center: ZERO,
            a: X,
            b: Y,
        }),
        faces: vec![((0..64).collect(), Some(0))],
        simple_stroke: true,
        ..Default::default()
    });
    scene.shapes.push(Shape {
        kind: Kind::Mesh,
        vertices: vec![[2., -1., 0.], [3., -1., 0.], [3., 1., 0.], [2., 1., 0.]],
        faces: vec![(vec![0, 1, 2, 3], Some(0))],
        ..Default::default()
    });
    for i in -16..16 {
        scene.shapes.push(Shape {
            vertices: vec![[i as f64, 2., 0.], [i as f64, 3., 0.]],
            paths: vec![vec![0, 1]],
            simple_stroke: true,
            ..Default::default()
        });
    }
    let pool = FramePool::new(4).unwrap();
    let run = |s: &Scene, steps, allocation| {
        let mut a = budget(steps);
        a.limits.allocation = allocation;
        let mut b = budget(steps);
        b.limits.allocation = allocation;
        let serial = render(s, &mut a, None);
        let parallel = render(s, &mut b, Some(&pool));
        assert_eq!(
            (a.steps, a.allocated, a.frame),
            (b.steps, b.allocated, b.frame)
        );
        match (serial, parallel) {
            (Ok(x), Ok(y)) => {
                assert_eq!(x.frames, y.frames);
                assert_eq!(x.frame_refs, y.frame_refs);
                assert!(y.parallel_frames > 0);
                Ok((b.steps, b.allocated))
            }
            (Err(x), Err(y)) => {
                assert_eq!((x.at, x.metric, x.code), (y.at, y.metric, y.code));
                Err((b.frame, y.metric.map(|x| x.0)))
            }
            _ => panic!("serial and parallel outcomes differ"),
        }
    };
    let (steps, bytes) = run(&scene, 10000000, 500000000).unwrap();
    for (steps, bytes, metric) in [
        (steps * 2 / 3, bytes, "steps"),
        (steps, bytes * 2 / 3, "allocation"),
    ] {
        let (frame, key) = run(&scene, steps, bytes).unwrap_err();
        assert_eq!(key, Some(metric));
        assert!(frame > 0);
    }
    scene.cameras = vec![scene.camera; 129];
    for i in [82, 87] {
        scene.cameras[i].eye = ZERO;
    }
    assert_eq!(run(&scene, 10000000, 500000000).unwrap_err(), (82, None));
}

#[test]
fn cancellation_can_interrupt_a_single_frame() {
    let mut scene = scene();
    scene.shapes = vec![
        Shape {
            kind: Kind::Mesh,
            vertices: vec![ZERO, X, Y],
            faces: vec![(vec![0, 1, 2], Some(0))],
            ..Default::default()
        };
        500
    ];
    let mut vm = Vm::new(Options::default());
    let mut calls = 0;
    vm.cancel = Some(Box::new(move || {
        calls += 1;
        Ok(calls == 3)
    }));
    let failure = workers::sample(&mut vm, &scene, &FramePool::new(4).unwrap()).unwrap_err();
    assert_eq!(failure.frame, Some(0));
    assert_eq!(failure.code, "E_BUDGET");
    assert_eq!(failure.message, "Compilation canceled");
    assert!(vm.steps > 0);
}
