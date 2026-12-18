use super::*;

fn rotated(axis: V3, angle: f64, m: Matrix) -> Matrix {
    let pair = pose::rotation(angle);
    m.map(|v| pose::rotate_vector(v, axis, pair))
}
fn scaled(x: f64, y: f64, z: f64) -> Matrix {
    [mul(X, x), mul(Y, y), mul(Z, z), ZERO]
}
fn near(actual: Matrix, expected: Matrix) {
    for (&a, b) in actual.iter().flatten().zip(expected.into_iter().flatten()) {
        assert!((a - b).abs() < 1e-11, "{actual:?} != {expected:?}");
    }
}

#[test]
fn half_turn_and_short_arc_in_a_parent_basis() {
    let mut scene = scene();
    for axis in [X, Y, Z] {
        for (start, stop, mid) in [
            (0., 180., 90.),
            (0., 270., -45.),
            (350., 10., 360.),
            (25., 85., 55.),
        ] {
            let compose = |angle| {
                let m = rotated(axis, angle, scaled(1., 3., 2.));
                if stop == 180. {
                    m
                } else {
                    rotated(Z, 28., rotated(Y, 42., m))
                }
            };
            scene.transforms = vec![vec![compose(start), compose(stop)]];
            let (cam, lens, poses) = scene.mix(0, 0.5, 0.).unwrap();
            assert_eq!((cam, lens), (scene.camera, scene.lens));
            near(poses[0], compose(mid));
        }
    }
}

#[test]
fn parent_shear_and_reflected_nonuniform_scale() {
    let mut scene = scene();
    let shear = rotated(Y, 21., IDENTITY).map(|c| linear(&scaled(3., 1., 2.), c));
    scene.transforms = vec![vec![shear, rotated(X, 120., shear)]];
    near(scene.mix(0, 0.25, 0.).unwrap().2[0], rotated(X, 30., shear));
    let mut a = rotated(Z, 15., scaled(1., 2., -1.));
    let mut b = rotated(Z, 135., scaled(9., 4., -5.));
    let mut target = rotated(Z, 45., scaled(3., 2.5, -2.));
    a[3] = [2., 0., -9.];
    b[3] = [6., -8., 3.];
    target[3] = [3., -2., -6.];
    scene.transforms = vec![vec![IDENTITY, a, b]];
    near(scene.mix(1, 0.25, 0.).unwrap().2[0], target);
}

#[test]
fn interpolate_cameras_and_lenses_before_orbiting() {
    let mut scene = scene();
    let a = Camera {
        near: 1.,
        far: 100.,
        at: 142,
        ..scene.camera
    };
    let b = Camera {
        eye: [4., 4., 10.],
        target: [2., 0., 0.],
        up: X,
        near: 3.,
        far: 200.,
        ..a
    };
    scene.cameras = vec![a, b];
    scene.lenses = vec![
        Lens {
            fx: 50.,
            fy: 80.,
            cx: 0.,
            cy: 30.,
            ortho: true,
        },
        Lens {
            fx: 100.,
            fy: 90.,
            cx: 100.,
            cy: 80.,
            ortho: true,
        },
    ];
    scene.transforms = vec![vec![IDENTITY, [X, Y, Z, [-2., 4., 8.]]]];
    let (cam, lens, poses) = scene.mix(0, 0.5, 0.).unwrap();
    assert_eq!(cam.eye, [2., 2., 10.]);
    assert_eq!(cam.target, [1., 0., 0.]);
    assert!((cam.up[0] - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-12);
    assert_eq!((cam.near, cam.far, cam.at), (2., 150., 142));
    assert_eq!(
        lens,
        Lens {
            fx: 75.,
            fy: 85.,
            cx: 50.,
            cy: 55.,
            ortho: true
        }
    );
    assert_eq!(poses[0][3], [-1., 2., 4.]);
    for angle in [-2.1e21, -110., 0., 360., 734.12] {
        let projected = scene.mix(0, 0.5, angle).unwrap().0;
        assert_eq!(projected, orbit(&cam, pose::rotation(angle)));
    }
}

#[test]
fn unsafe_intervals_preserve_authored_cuts() {
    let mut scene = scene();
    for other in [scaled(-1., 1., 1.), [X, X, Y, ZERO]] {
        scene.transforms = vec![vec![IDENTITY, other]];
        assert!(scene.mix(0, 0.5, 0.).is_none());
    }
    scene.transforms.clear();
    for other in [
        Camera {
            eye: [0., 0., -3.],
            ..scene.camera
        },
        Camera {
            up: [0., -1., 0.],
            ..scene.camera
        },
    ] {
        scene.cameras = vec![scene.camera, other];
        assert!(scene.mix(0, 0.25, 0.).is_none());
    }
    scene.cameras.clear();
    scene.lenses = vec![
        scene.lens,
        Lens {
            ortho: false,
            ..scene.lens
        },
    ];
    assert!(scene.mix(0, 0.5, 0.).is_none());
}
