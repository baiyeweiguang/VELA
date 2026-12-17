//! Column-major affine transformations with exact singularity tests.
use super::*;
use crate::math::sincos;
use crate::render::{add, cross, dot, linear, mul, positive_mod, transformed_point, Matrix, V3};

pub(super) const IDENTITY: Matrix = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]];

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

fn affine(data: [f64; 16], at: usize) -> Result<Matrix> {
    if data.iter().any(|x| !x.is_finite() || x.abs() > 1e24) {
        return Err(invalid(at, PARAM_RANGE));
    }
    if [data[3], data[7], data[11], data[15]] != [0.0, 0.0, 0.0, 1.0] {
        return Err(invalid(at, "The last row of a 3D affine matrix must be 0 0 0 1. Perspective transforms are unsupported"));
    }
    let matrix: Matrix = std::array::from_fn(|i| [data[4 * i], data[4 * i + 1], data[4 * i + 2]]);
    if !invertible(matrix[0], matrix[1], matrix[2]) {
        return Err(invalid(at, "3D affine matrix is not invertible"));
    }
    Ok(matrix)
}

fn validate_linear(at: usize, matrix: &Matrix) -> Result<()> {
    if matrix[..3]
        .iter()
        .flatten()
        .any(|x| !x.is_finite() || x.abs() > 1e24)
    {
        return Err(invalid(at, "Transform matrix is out of range"));
    }
    Ok(())
}

pub(super) fn product(at: usize, parent: &Matrix, mut local: Matrix) -> Result<Matrix> {
    for column in &mut local[..3] {
        *column = linear(parent, *column);
    }
    validate_linear(at, &local)?;
    local[3] = transform_point(at, parent, local[3])?;
    Ok(local)
}

pub(super) fn rotation(degrees: f64) -> (f64, f64) {
    sincos(positive_mod(degrees, 360.0).to_radians())
}

pub(super) fn rotate_vector(v: V3, axis: V3, (s, c): (f64, f64)) -> V3 {
    add(
        add(mul(v, c), mul(cross(axis, v), s)),
        mul(axis, dot(axis, v) * (1.0 - c)),
    )
}

pub(super) fn transform_point(at: usize, m: &Matrix, p: V3) -> Result<V3> {
    transformed_point(m, p)
        .ok_or_else(|| invalid(at, "Transformed coordinates exceed the 3D coordinate range"))
}

pub(super) fn matrix_values(matrix: &Matrix) -> [f64; 16] {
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
fn parse(mut text: &str, at: usize) -> Result<Matrix> {
    let malformed = || {
        invalid(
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
                        return Err(invalid(at, "3D scale factors cannot be zero"));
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

fn transform_value(vm: &mut Vm, value: &Value, at: usize) -> Result<Matrix> {
    const INVALID: &str = "A 3D transform matrix requires 16 numbers in column-major order";
    let data = match value {
        Value::Matrix(m) => {
            vm.charge(at, 16, 320)?;
            m.values
                .as_slice()
                .try_into()
                .map_err(|_| invalid(at, INVALID))?
        }
        Value::Array(a) => {
            vm.charge(at, 16, 320)?;
            let values = a.borrow();
            if values.len() != 16 {
                return Err(invalid(at, INVALID));
            }
            let mut data = [0.; 16];
            for (d, v) in data.iter_mut().zip(values.iter()) {
                *d = v.as_num().ok_or_else(|| invalid(at, INVALID))?;
            }
            data
        }
        _ => {
            let text = vm.svg_value(value, at)?;
            vm.charge(at, text.chars().count(), 0)?;
            return parse(&text, at);
        }
    };
    affine(data, at)
}

pub(super) fn transforms(
    vm: &mut Vm,
    active: &Active,
    scope: &mut Scope,
    value: Value,
    at: usize,
) -> Result<()> {
    let dynamic = value.callable();
    let mut local = if dynamic {
        vec![]
    } else {
        vec![transform_value(vm, &value, at)?]
    };
    let parent = &scope.world;
    let mut pose = |vm: &mut Vm, i: usize, args: &[Value]| {
        if dynamic {
            let value = vm.call(value.clone(), args.to_vec(), at)?;
            local.push(transform_value(vm, &value, at)?);
        }
        let matrix = *local.last().unwrap();
        let base = &parent[if parent.len() > 1 { i } else { 0 }];
        if *base == IDENTITY {
            return Ok(matrix);
        }
        vm.charge(at, 12, if dynamic || i == 0 { 576 } else { 0 })?;
        product(at, base, matrix)
    };
    let world = if dynamic || parent.len() > 1 {
        clock::sample(vm, active, at, "transform", &mut pose)?
    } else {
        vec![pose(vm, 0, &[])?]
    };
    if world.len() > 1 {
        let mut c = active.borrow_mut();
        scope.track = Some(c.scene.transforms.len());
        c.scene.transforms.push(world.clone());
    }
    scope.world = Rc::new(world);
    scope.local = Rc::new(local);
    Ok(())
}
