//! Column-major matrix arithmetic for transforms and numerical queries.
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{ToPrimitive, Zero};
pub fn inverse(values: &[f64]) -> Result<Vec<f64>, &'static str> {
    // Lift each row onto its own binary integer grid. Fraction-free
    // Gauss-Jordan distinguishes tiny scales from a singular matrix.
    let n = match values.len() {
        9 => 3,
        16 => 4,
        _ => return Err("Expected a 3x3 or 4x4 matrix"),
    };
    let mut rows = Vec::with_capacity(n);
    for i in 0..n {
        let ratios: Vec<_> = values[i..]
            .iter()
            .step_by(n)
            .map(|&v| BigRational::from_float(v).ok_or("Matrix operations require finite numbers"))
            .collect::<Result<_, _>>()?;
        let scale = ratios.iter().map(|v| v.denom()).max().unwrap();
        let mut row = ratios
            .iter()
            .map(|v| v.numer() * (scale / v.denom()))
            .collect::<Vec<_>>();
        row.extend((0..n).map(|j| {
            if i == j {
                scale.clone()
            } else {
                BigInt::zero()
            }
        }));
        rows.push(row);
    }
    let mut previous = BigInt::from(1);
    for i in 0..n {
        let k = (i..n)
            .find(|&k| !rows[k][i].is_zero())
            .ok_or("Matrix is not invertible")?;
        rows.swap(i, k);
        let pivot_row = rows[i].clone();
        for (j, row) in rows.iter_mut().enumerate() {
            if j == i {
                continue;
            }
            let factor = row[i].clone();
            for (v, u) in row.iter_mut().zip(&pivot_row) {
                *v = (&*v * &pivot_row[i] - &factor * u) / &previous;
            }
        }
        previous = pivot_row[i].clone();
    }
    let mut out = Vec::with_capacity(n * n);
    for j in n..2 * n {
        for row in &rows {
            let v = BigRational::new_raw(row[j].clone(), previous.clone())
                .to_f64()
                .filter(|v| v.is_finite())
                .ok_or("Inverse matrix exceeds the finite numeric range")?;
            out.push(v);
        }
    }
    Ok(out)
}

pub fn coefficients(name: &str, args: &[f64]) -> Option<[f64; 6]> {
    Some(match (name, args) {
        ("translate", [x, ..]) if args.len() <= 2 => {
            [1., 0., 0., 1., *x, args.get(1).copied().unwrap_or(0.)]
        }
        ("scale", [x, ..]) if args.len() <= 2 => [*x, 0., 0., *args.last().unwrap(), 0., 0.],
        ("matrix", [a, b, c, d, e, f]) => [*a, *b, *c, *d, *e, *f],
        ("rotate", [angle, ..]) if matches!(args.len(), 1 | 3) => {
            let d = libm::remainder(*angle, 360.);
            let q = (d / 90.).round_ties_even();
            let (s, c) = crate::math::sincos((d - 90. * q).to_radians());
            let (s, c) = match (q as i32).rem_euclid(4) {
                1 => (c, -s),
                2 => (-s, -c),
                3 => (-c, s),
                _ => (s, c),
            };
            let (x, y) = if args.len() == 3 {
                (args[1], args[2])
            } else {
                (0., 0.)
            };
            [c, s, -s, c, x - c * x + s * y, y - s * x - c * y]
        }
        ("skewX" | "skewY", [angle]) => {
            let (s, c) = crate::math::sincos(angle.to_radians());
            if name == "skewX" {
                [1., 0., s / c, 1., 0., 0.]
            } else {
                [1., s / c, 0., 1., 0., 0.]
            }
        }
        _ => return None,
    })
}
