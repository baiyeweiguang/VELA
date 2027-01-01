use super::*;
fn render(s: &Scene, b: &mut Budget) -> Res<Frame> {
    visible(s, b, &mut ())
}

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
    let result = render(&scene, &mut budget(100_000)).unwrap();
    let entries = &result.entries;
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
        ]
        .into(),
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
    let result = render(&scene, &mut budget(100_000)).unwrap();
    let entries = &result.entries;
    assert_eq!(entries.len(), 2);
    let Payload::Path(stroke) = &entries[1].payload else {
        panic!()
    };
    assert_eq!(
        stroke
            .verbs
            .iter()
            .filter(|v| matches!(v, crate::vector::Verb::Line(..)))
            .count(),
        4
    );
    let Payload::Path(fill) = &entries[0].payload else {
        panic!()
    };
    assert_eq!(
        fill.verbs
            .iter()
            .filter(|v| matches!(v, crate::vector::Verb::Line(..)))
            .count(),
        3
    );
}

#[test]
fn native_conic_matches_the_independently_decoded_export() {
    let mut s = scene();
    s.shapes.push(Shape {
        kind: Kind::Ellipse,
        oval: Some(Oval {
            center: [0.242, 0., 0.],
            a: [1., 0.08, 0.],
            b: [0., 0.26, 0.],
        }),
        simple_stroke: true,
        paint_server: true,
        paths: vec![vec![0, 1]],
        ..Shape::default()
    });
    let frame = render(&s, &mut budget(100_000)).unwrap();
    let Payload::Arc { data, verbs } = &frame.entries[0].payload else {
        panic!("expected an arc")
    };
    use crate::vector::Verb;
    use svgtypes::SimplePathSegment::*;
    let decoded: Vec<_> = svgtypes::SimplifyingPathParser::from(data.as_ref())
        .map(|v| match v.unwrap() {
            MoveTo { x, y } => Verb::Move(x, y),
            CurveTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => Verb::Cubic(x1, y1, x2, y2, x, y),
            ClosePath => Verb::Close,
            _ => panic!("expected an arc"),
        })
        .collect();
    assert_eq!(verbs.as_ref(), decoded);
}
