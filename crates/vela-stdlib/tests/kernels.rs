//! Exercise the standard library without a VM or a project directory.
#[cfg(feature = "media")]
use vela_stdlib::audio::{noise, Argument, Op};
use vela_stdlib::{matrix::inverse, number::Function};

#[test]
fn math_names_and_special_values_survive_resolution() {
    for (name, args, expected) in [
        ("min", &[0., -0.][..], -0.0_f64),
        ("max", &[-0., 0.], 0.),
        ("round", &[-0.5], -0.),
        ("imul", &[4294967295., 2.], -2.),
        ("pow", &[f64::NAN, 0.], 1.),
        ("hypot", &[2., 3., 6.], 7.),
    ] {
        let f = Function::resolve(name).unwrap();
        assert_eq!(f.name(), name);
        assert_eq!(f.call(args).to_bits(), expected.to_bits());
    }
    assert!(Function::resolve("random").is_none());
    #[cfg(feature = "media")]
    assert_eq!(noise(0, 0), 2. * vela_stdlib::math::random(0, 1) - 1.);
}

#[cfg(feature = "media")]
#[test]
fn delay_reserves_before_allocation_and_owns_its_history() {
    use Argument::{Literal, Source};
    let args = [Source(0), Literal(0.01), Literal(0.), Literal(1.)];
    let denied = Op::prepare("delay", &args, None, 8000., Err);
    assert_eq!(denied.err(), Some(512 + 16 * (4 + 80)));
    let create = || Op::prepare("delay", &args, None, 8000., |_| Ok::<_, ()>(())).unwrap();
    let mut a = create();
    let mut b = create();
    for n in 0..=80 {
        let frame = |op: &mut Op, sample| {
            op.process(&args, 1, &[[sample; 2]], n as f64 / 8000., n, 8000.)
                .unwrap()
        };
        assert_eq!(frame(&mut a, f64::from(n == 0)), [f64::from(n == 80); 2]);
        assert_eq!(frame(&mut b, 0.), [0.; 2]);
    }
}

#[cfg(feature = "mdct")]
#[test]
fn inverse_mdct_agrees_on_sparse_and_dense_frames() {
    use vela_stdlib::audio::mdct::Transform;
    let mut transform = Transform::new(16);
    let sparse = transform.decode([(3, 0.5)].into());
    let dense = transform.decode(
        (0..16)
            .map(|k| (k, if k == 3 { 0.5 } else { 0. }))
            .collect(),
    );
    assert_eq!(sparse.len(), 32);
    assert!(sparse.iter().any(|x| x.abs() > 0.1));
    for (a, b) in sparse.into_iter().zip(dense) {
        assert!((a - b).abs() < 1e-14);
    }
}

#[test]
fn exact_inverse_distinguishes_tiny_scales_from_singular_transforms() {
    let mut m = [1e-200, 0., 0., 0., 1e-200, 0., 0., 0., 1.];
    assert_eq!(inverse(&m).unwrap()[0], 1e200);
    m[0] = 0.;
    assert_eq!(inverse(&m).unwrap_err(), "Matrix is not invertible");
}
