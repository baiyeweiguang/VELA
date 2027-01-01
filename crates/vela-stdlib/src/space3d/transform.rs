//! Column-major affine transformations with exact singularity tests.
use super::*;
use crate::geometry::{ExactSum, PARAM_RANGE};
use std::sync::LazyLock;
pub fn decimal(input: &str, at: usize) -> Res<f64> {
    input
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|n| n.abs() <= 1e24)
        .ok_or_else(|| Failure::geometry(at, PARAM_RANGE))
}

pub fn split_xyz(s: &str) -> Vec<&str> {
    static DELIMITER: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"[\s,]+").unwrap());
    DELIMITER.split(s.trim()).collect()
}

pub fn parse_components<const N: usize>(fields: &[&str], at: usize) -> Res<[f64; N]> {
    if fields.len() != N {
        return Err(Failure::geometry(
            at,
            format!("Expected {N} coordinate components"),
        ));
    }
    let mut result = [0.; N];
    for (x, s) in result.iter_mut().zip(fields) {
        *x = decimal(s, at)?;
    }
    Ok(result)
}

pub const IDENTITY: Matrix = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]];

fn invertible(x: V3, y: V3, z: V3) -> bool {
    // The floor covers a subnormal intermediate times a component as
    // large as 1e24. Near the error bound compute the exact determinant.
    let largest = |v: V3| v[0].abs().max(v[1].abs()).max(v[2].abs());
    let scale = largest(x) * largest(y) * largest(z);
    if dot(cross(x, y), z).abs() > (64.0 * f64::EPSILON * scale).max(1e-280) {
        return true;
    }
    let mut det = ExactSum::<3>::default();
    for (i, xi) in x.into_iter().enumerate() {
        let j = (i + 1) % 3;
        let k = (i + 2) % 3;
        det.add_product(xi, y[j], z[k], 1);
        det.add_product(xi, y[k], z[j], -1);
    }
    det.sign() != 0
}

pub fn affine(data: [f64; 16], at: usize) -> Res<Matrix> {
    if data.iter().any(|x| !x.is_finite() || x.abs() > 1e24) {
        return Err(Failure::geometry(at, PARAM_RANGE));
    }
    if [data[3], data[7], data[11], data[15]] != [0.0, 0.0, 0.0, 1.0] {
        return Err(Failure::geometry(at, "The last row of a 3D affine matrix must be 0 0 0 1. Perspective transforms are unsupported"));
    }
    let matrix: Matrix = std::array::from_fn(|i| [data[4 * i], data[4 * i + 1], data[4 * i + 2]]);
    if !invertible(matrix[0], matrix[1], matrix[2]) {
        return Err(Failure::geometry(at, "3D affine matrix is not invertible"));
    }
    Ok(matrix)
}

fn validate_linear(at: usize, matrix: &Matrix) -> Res<()> {
    if matrix[..3]
        .iter()
        .flatten()
        .any(|x| !x.is_finite() || x.abs() > 1e24)
    {
        return Err(Failure::geometry(at, "Transform matrix is out of range"));
    }
    Ok(())
}

pub fn product(at: usize, parent: &Matrix, mut local: Matrix) -> Res<Matrix> {
    for column in &mut local[..3] {
        *column = linear(parent, *column);
    }
    validate_linear(at, &local)?;
    local[3] = transform_point(at, parent, local[3])?;
    Ok(local)
}

pub fn rotate_vector(v: V3, axis: V3, (s, c): (f64, f64)) -> V3 {
    add(
        add(mul(v, c), mul(cross(axis, v), s)),
        mul(axis, dot(axis, v) * (1.0 - c)),
    )
}

pub fn transform_point(at: usize, m: &Matrix, p: V3) -> Res<V3> {
    transformed_point(m, p).ok_or_else(|| {
        Failure::geometry(at, "Transformed coordinates exceed the 3D coordinate range")
    })
}

// Work on four independent vertices at a time so LLVM can pack the
// multiply/adds. Use the same order as transformed_point, including the
// last translation. Keep the bounds check outside the arithmetic loop.
pub fn transform_points(at: usize, m: &Matrix, points: &[V3]) -> Res<Vec<V3>> {
    let mut result = Vec::with_capacity(points.len());
    let (blocks, tail) = points.as_chunks::<4>();
    for block in blocks {
        let world = block.map(|p| add(linear(m, p), m[3]));
        if !world.iter().flatten().all(|x| x.abs() <= 1e24) {
            return Err(Failure::geometry(
                at,
                "Transformed coordinates exceed the 3D coordinate range",
            ));
        }
        result.extend_from_slice(&world);
    }
    for &point in tail {
        result.push(transform_point(at, m, point)?);
    }
    Ok(result)
}

pub fn matrix_values(matrix: &Matrix) -> [f64; 16] {
    std::array::from_fn(|i| {
        if i % 4 != 3 {
            matrix[i / 4][i % 4]
        } else if i == 15 {
            1.0
        } else {
            0.0
        }
    })
}

// Parse and apply one operation at a time. A bad scale or a singular matrix
// must be reported before any syntax error later in the same transform.
pub fn parse(mut text: &str, at: usize) -> Res<Matrix> {
    let malformed = || {
        Failure::geometry(
            at,
            "transform supports translate, scale, rotateX, rotateY, rotateZ and matrix3d",
        )
    };
    let mut m = IDENTITY;
    let mut first = true;
    while !text.is_empty() {
        let (op, tail) = text.split_once('(').ok_or_else(malformed)?;
        let (body, next) = tail.split_once(')').ok_or_else(malformed)?;
        if body.contains('(') {
            return Err(malformed());
        }
        let op = op.trim();
        match op {
            "matrix3d" => {
                // Commas in matrix3d delimit individual numbers. Consecutive
                // commas represent an empty component, just as in SVG matrices.
                let mut fields = Vec::with_capacity(16);
                for part in body.split(',') {
                    if part.trim().is_empty() {
                        fields.push("");
                    } else {
                        fields.extend(part.split_whitespace().take(17));
                    }
                    if fields.len() > 16 {
                        break;
                    }
                }
                let local = affine(parse_components(&fields, at)?, at)?;
                m = if first {
                    local
                } else {
                    product(at, &m, local)?
                };
            }
            "translate" => m[3] = transform_point(at, &m, parse_components(&split_xyz(body), at)?)?,
            "scale" => {
                let parts = split_xyz(body);
                let factors: V3 = if parts.len() == 1 {
                    [decimal(parts[0], at)?; 3]
                } else {
                    parse_components(&parts, at)?
                };
                for (column, factor) in m.iter_mut().zip(factors) {
                    if factor == 0.0 {
                        return Err(Failure::geometry(at, "3D scale factors cannot be zero"));
                    }
                    *column = mul(*column, factor);
                }
                validate_linear(at, &m)?;
            }
            "rotateX" | "rotateY" | "rotateZ" => {
                let axis = IDENTITY[(op.as_bytes()[6] - b'X') as usize];
                let angle = rotation(decimal(body, at)?);
                let base = m;
                for j in 0..3 {
                    m[j] = linear(&base, rotate_vector(IDENTITY[j], axis, angle));
                }
                validate_linear(at, &m)?;
            }
            _ => return Err(malformed()),
        }
        first = false;
        text = next.trim_start();
    }
    Ok(m)
}

#[cfg(test)]
#[test]
fn packed_vertices_match_scalar_rounding_and_limits() {
    let m = [
        [1.1, 0.25, 0.],
        [0.125, -2., 0.5],
        [1e3, 0.1, -0.],
        [-7., 0., -0.],
    ];
    let mut points = vec![[-0., 0., 0.]];
    points.extend((0..73).map(|i| [i as f64 / 3., i as f64 * 1.3, -(i as f64) / 7.]));
    for n in [0, 1, 3, 4, 7, 8, 9, 74] {
        let results = transform_points(17, &m, &points[..n]).unwrap();
        assert_eq!(results.len(), n);
        for (p, &original) in results.iter().zip(&points) {
            assert_eq!(
                p.map(f64::to_bits),
                transform_point(17, &m, original).unwrap().map(f64::to_bits)
            );
        }
    }
    for index in [6, 72] {
        let mut input = points.clone();
        input[index][2] = 1e24;
        let err = transform_points(17, &m, &input).unwrap_err();
        let scalar = transform_point(17, &m, input[index]).unwrap_err();
        assert_eq!(
            (err.code, err.at, err.message),
            (scalar.code, scalar.at, scalar.message)
        );
    }
}
