use super::*;
use std::collections::{HashMap, HashSet};

fn segment(x: f64, y: f64, end: f64) -> Shape {
    Shape {
        vertices: vec![[x, y, 0.], [end, y, 0.]],
        paths: vec![vec![0, 1]],
        ..Default::default()
    }
}
fn animated(shapes: Vec<Shape>) -> Scene {
    let mut s = scene();
    s.orbit = Some(Orbit::default());
    s.shapes = shapes;
    for (i, shape) in s.shapes.iter_mut().enumerate() {
        shape.at = i + 1;
    }
    s
}
fn linked(s: &Scene, styles: &[ShapeStyle]) -> HashMap<usize, usize> {
    assembly::links(&mut Vm::new(Options::default()), s, styles, &HashSet::new()).unwrap()
}
fn translate(x: f64) -> Matrix {
    [X, Y, Z, [x, 0., 0.]]
}

#[test]
fn seam_contacts_ignore_pinned_strokes_and_other_scopes() {
    let s = animated(vec![
        segment(-1., 0., 1.),
        segment(0., 0., 2.),
        segment(1., 0.05, -1.),
        segment(0., 1., 2.),
        segment(2.01, 1., 3.),
        segment(3., 1., 5.),
        segment(1., 0., 2.),
    ]);
    let mut styles = vec![ShapeStyle::default(); 7];
    styles[2].style.insert("stroke-width".into(), "2px".into());
    styles[4]
        .style
        .insert("stroke-width".into(), "inherit".into());
    styles[3].scopes.push(1);
    styles[4].scopes.push(1);
    styles[5].scopes.push(2);
    let pinned = HashSet::from([6]);
    let run = |vm: &mut Vm| assembly::links(vm, &s, &styles, &pinned);
    let mut vm = Vm::new(Options::default());
    assert_eq!(
        run(&mut vm).unwrap(),
        HashMap::from([(0, 0), (1, 0), (2, 0), (3, 3), (4, 3)])
    );
    for index in [1, 5, 8, 10, 14] {
        let mut vm = Vm::new(Options::default());
        let mut calls = 0;
        vm.cancel = Some(Box::new(move || {
            calls += 1;
            Ok(calls == index)
        }));
        let error = run(&mut vm).unwrap_err();
        assert_eq!(error.message, "Compilation canceled");
    }
    for (name, limit) in [("steps", 84), ("allocation", 4096)] {
        let mut vm = Vm::new(Options::default());
        vm.limits.set(name, limit);
        let e = run(&mut vm).unwrap_err();
        assert_eq!(e.details["budget"]["metric"], name);
    }
}

#[test]
fn relative_motion_and_explicit_articulated_parent() {
    let mut s = animated(vec![
        segment(0., 0., 1.),
        segment(0., 0., 1.),
        segment(5., 0., 6.),
        segment(0., 0., 1.),
        segment(0., 1., 1.),
    ]);
    let singular = [ZERO, Y, Z, ZERO];
    s.transforms = vec![
        vec![translate(5.), translate(8.)],
        vec![singular, IDENTITY],
        vec![IDENTITY, translate(3.)],
        vec![singular, IDENTITY],
    ];
    for (shape, track) in [0, 1, 2, 3, 0].into_iter().enumerate() {
        s.shapes[shape].motion = Some(shape);
        s.motions.push(Motion { shape, track });
    }
    let mut styles = vec![ShapeStyle::default(); 5];
    styles[1].motion_group = Some(7);
    styles[4].motion_group = Some(7);
    assert_eq!(
        linked(&s, &styles),
        HashMap::from([(0, 0), (1, 1), (2, 0), (4, 1)])
    );
}

#[test]
fn inverse_can_be_finite_when_determinant_underflows() {
    let mut s = animated(vec![segment(0., 0., 1.); 2]);
    for i in 0..2 {
        s.shapes[i].motion = Some(i);
        s.motions.push(Motion { shape: i, track: i });
    }
    let styles = vec![ShapeStyle::default(); 2];
    for (scale, together) in [
        (2f64.powi(-540), true),
        (-0.25, true),
        (f64::from_bits(1), false),
    ] {
        let poses = [ZERO, X].map(|p| [X, mul(Y, scale), mul(Z, scale), p]);
        s.transforms = vec![vec![IDENTITY, translate(1.)], poses.to_vec()];
        assert_eq!(!linked(&s, &styles).is_empty(), together);
    }
}

#[test]
fn overlapping_boxes_join_islands_and_painted_scopes_link_strokes() {
    let mesh = Shape {
        kind: Kind::Mesh,
        vertices: vec![
            ZERO,
            X,
            [1., 1., 0.],
            ZERO,
            Y,
            [-1., 1., 0.],
            [1. + 1e-9, 1., 0.],
            [2., 1., 0.],
            [2., 2., 0.],
            [4., 0., 0.],
            [5., 0., 0.],
            [4., 1., 0.],
        ],
        faces: (0..12)
            .step_by(3)
            .map(|i| (vec![i, i + 1, i + 2], Some(0)))
            .collect(),
        ..Default::default()
    };
    let mut s = animated(vec![mesh]);
    let styles = vec![
        ShapeStyle {
            scopes: vec![1],
            ..Default::default()
        };
        2
    ];
    let mut vm = Vm::new(Options::default());
    let (copy, paints) = assembly::islands(
        &mut vm,
        &s,
        &styles,
        &HashMap::new(),
        &[vec!["teal".into()]],
    )
    .unwrap();
    let colors = copy.unwrap().shapes[0]
        .faces
        .iter()
        .map(|f| f.1)
        .collect::<Vec<_>>();
    assert_eq!(colors, [Some(1), Some(1), Some(1), Some(2)]);
    assert_eq!(paints, HashMap::from([(1, 0), (2, 0)]));
    s.shapes.push(segment(0., 0.25, 0.5));
    assert_eq!(linked(&s, &styles), HashMap::from([(0, 0), (1, 0)]));
}
