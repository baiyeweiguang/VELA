//! Numeric contract for compile-time matrices and SVG transform parsing.
use std::rc::Rc;
use vela_core::{runtime::builtins::Matrix, Execution, Options, Result, Value};

fn matrix(values: &[f64]) -> Matrix {
    Matrix::from_array(values, 0).unwrap()
}
fn parse(text: &str) -> Matrix {
    Matrix::parse(text, 0).unwrap()
}
fn vector(matrix: &Matrix, v: &[f64]) -> Result<Vec<f64>> {
    let mut vm = Execution::new(Options::default());
    let m = Value::Matrix(Rc::new(matrix.clone()));
    let input = Value::array(v.iter().copied().map(Value::Num).collect());
    let output = vm.matrix_product(&m, &input, 0)?;
    Ok(output
        .items()
        .unwrap()
        .iter()
        .map(|x| x.as_num().unwrap())
        .collect())
}

#[test]
fn column_order_and_input_snapshot() {
    let mut values: Vec<_> = (1..=16).map(f64::from).collect();
    let m = matrix(&values);
    values[0] = -1.;
    assert_eq!(m.values, (1..=16).map(f64::from).collect::<Vec<_>>());
    assert_eq!(vector(&m, &[1., 0., 0., 0.]).unwrap(), [1., 2., 3., 4.]);
    assert_eq!(
        vector(&m.transpose(), &[1., 0., 0., 0.]).unwrap(),
        [1., 5., 9., 13.]
    );
    let m = matrix(&[1., 2., 3., 4., 5., 6.]);
    assert_eq!(m.values, [1., 2., 0., 3., 4., 0., 5., 6., 1.]);
    assert_eq!(m.svg(0).unwrap(), "matrix(1 2 3 4 5 6)");
    assert_eq!(parse(&m.svg(0).unwrap()), m);
}

#[test]
fn product_order_and_full_transpose() {
    for (a, b, p, d, expected) in [
        (
            matrix(&[1., 0., 0., 1., 10., 20.]),
            matrix(&[0., 1., -1., 0., 0., 0.]),
            vec![1., 2.],
            vec![1., 2., 0.],
            vec![8., 21.],
        ),
        (
            matrix(&[
                1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 10., 20., 30., 1.,
            ]),
            matrix(&[
                0., 1., 0., 0., -1., 0., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
            ]),
            vec![1., 2., 3.],
            vec![1., 2., 3., 0.],
            vec![8., 21., 33.],
        ),
    ] {
        let m = a.mul(&b, 0).unwrap();
        assert_eq!(vector(&m, &p).unwrap(), expected);
        assert_eq!(vector(&a, &vector(&b, &p).unwrap()).unwrap(), expected);
        assert_ne!(vector(&b.mul(&a, 0).unwrap(), &p).unwrap(), expected);
        assert_eq!(vector(&m, &d).unwrap(), vector(&b, &d).unwrap());
        let inv = m.inverse(0).unwrap();
        assert_eq!(vector(&inv, &expected).unwrap(), p);
        assert_eq!(m.transpose().transpose(), m);
        assert_eq!(m.transpose(), b.transpose().mul(&a.transpose(), 0).unwrap());
        assert_eq!(m.transpose().inverse(0).unwrap(), inv.transpose());
        assert_eq!(vector(&inv.mul(&m, 0).unwrap(), &d).unwrap(), d);
        assert!(m.transpose().svg(0).is_err());
    }
}

#[test]
fn projective_inverse_and_homogeneous_coordinates() {
    let m = matrix(&[
        0., 2., 0., 0., 1., 0., 0., 0., 0., 0., 1., 0.5, 3., 4., 5., 1.,
    ]);
    let p = [1., 2., 4., 1.];
    let out = vector(&m, &p).unwrap();
    assert_eq!(out, [5., 6., 9., 3.]);
    assert_eq!(vector(&m, &p[..3]).unwrap(), [5. / 3., 2., 3.]);
    let inv = m.inverse(0).unwrap();
    for (actual, expected) in vector(&inv, &out).unwrap().iter().zip(p) {
        assert!((actual - expected).abs() < 1e-12);
    }
    assert_eq!(vector(&m, &[0., 0., -2., 1.]).unwrap(), [3., 4., 3., 0.]);
    assert!(vector(&m, &[0., 0., -2.])
        .unwrap_err()
        .message
        .contains("at infinity"));
    for (i, v) in m.mul(&inv, 0).unwrap().values.iter().enumerate() {
        let expected = if i % 5 == 0 { 1. } else { 0. };
        assert!((v - expected).abs() < 1e-12);
    }
}

#[test]
fn invalid_values_and_singular_matrices() {
    for data in [&[][..], &[0.; 9], &[0.; 17], &[f64::NAN; 16]] {
        assert!(Matrix::from_array(data, 0).is_err());
    }
    for expr in [
        "matrix([true,true,true,true,true,true])",
        r#"matrix(["1","1","1","1","1","1"])"#,
        "matrix([1,0,0,1,0,0])*[true,2]",
    ] {
        let source = format!("vela! 0.7;const m={expr};svg!;");
        assert_eq!(
            Execution::new(Options::default())
                .compile(vela_core::Output::SVG, &source)
                .unwrap_err()
                .code,
            "E_TYPE"
        );
    }
    for data in [
        &[0.; 6][..],
        &[1., 2., 2., 4., 5., 6.],
        &[7., 21., 29., 87., 0., 0.],
        &[0.; 16],
    ] {
        assert!(matrix(data)
            .inverse(0)
            .unwrap_err()
            .message
            .contains("not invertible"));
    }
    assert_eq!(
        vector(&parse("scale(1e-200)").inverse(0).unwrap(), &[1., 1.]).unwrap(),
        [1e200; 2]
    );
    assert!(parse("scale(5e-324)")
        .inverse(0)
        .unwrap_err()
        .message
        .contains("finite numeric range"));
    let large = parse("scale(1e308)");
    for arg in [&[][..], &[1., f64::INFINITY], &[2., 0.], &[0.; 4]] {
        assert!(vector(&large, arg).is_err());
    }
    assert!(large.mul(&large, 0).is_err());
    assert!(large.mul(&matrix(&[0.; 16]), 0).is_err());
}

#[test]
fn pivot_and_list_order() {
    let text = " translate(1e1, .5), rotate(450 20 30)scale(2 -1) ";
    let commands = Matrix::commands(text, 0).unwrap();
    assert_eq!(commands[1], ("rotate".into(), vec![450., 20., 30.]));
    let m = parse(text);
    assert_eq!(m, Matrix::compose(&commands, 0).unwrap());
    assert_eq!(m, matrix(&[0., 2., 1., 0., 60., 10.5]));
    assert_eq!(
        vector(&parse("rotate(-90 3 5)"), &[3., 5.]).unwrap(),
        [3., 5.]
    );
    assert_eq!(
        parse("matrix(1 2 3 4 5 6)"),
        matrix(&[1., 2., 3., 4., 5., 6.])
    );
    let v = vector(&parse("skewX(45) skewY(20)"), &[1., 0.]).unwrap();
    let t = 20_f64.to_radians().tan();
    assert!((v[0] - 1. - t).abs() < 1e-12 && (v[1] - t).abs() < 1e-12);
}

#[test]
fn identity_and_angle_reduction() {
    for text in ["", " ", "none", "rotate(360)", "rotate(90) rotate(-90)"] {
        assert_eq!(parse(text), Matrix::default());
    }
    assert_eq!(parse("rotate(1e20)"), parse("rotate(-80)"));
    assert_eq!(parse("rotate(390)"), parse("rotate(30)"));
}

#[test]
fn invalid_syntax_does_not_return_a_partial_transform() {
    for text in [
        "scale()",
        "translate(1,)",
        "translate(,1)",
        "scale(2),",
        "rotate(45 1)",
        "skewX(30 2)",
        "scale(2 3 4)",
        "translate(1,,2)",
        "rotate(90) junk",
        "rotate(90),,scale(2)",
        "translate(1e400)",
        "matrix(1 2 3)",
        "foo(1)",
        "inverse()",
        "skewY(NaN)",
        "rotate(2rad)",
        "translate(10px,20px) rotate(90deg)",
        "matrix3d(1 0 0 0 0 1 0 0 0 0 1 0 0 0 0 1)",
    ] {
        assert!(
            Matrix::parse(text, 0).is_err(),
            "unexpectedly accepted {text}"
        );
    }
}
