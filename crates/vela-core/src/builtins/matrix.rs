//! Column-major homogeneous transforms. Preserve the last row even in 2D,
//! because transposing a translation produces a projective transform.
use super::*;
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{ToPrimitive, Zero};
use regex::Regex;
use std::sync::LazyLock;

#[derive(Clone, Debug, PartialEq)]
pub struct Matrix {
    pub values: Vec<f64>,
}

impl Default for Matrix {
    fn default() -> Self {
        Self {
            values: vec![1., 0., 0., 0., 1., 0., 0., 0., 1.],
        }
    }
}

fn finite(v: f64, at: usize) -> Result<f64> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(type_error(at, "Matrix operations require finite numbers"))
    }
}

fn coords(values: &[Value], at: usize) -> Result<Vec<f64>> {
    values
        .iter()
        .map(|v| finite(v.as_num().unwrap_or(f64::NAN), at))
        .collect()
}

fn svg_error(at: usize, s: impl Into<String>) -> Error {
    Error::new(at, "E_SVG_VALUE", format!("transform: {}", s.into()))
}

impl Matrix {
    pub fn new(values: Vec<f64>, at: usize) -> Result<Self> {
        if !matches!(values.len(), 9 | 16) {
            return Err(type_error(at, "Expected a 3x3 or 4x4 matrix"));
        }
        for &v in &values {
            finite(v, at)?;
        }
        Ok(Self { values })
    }
    pub fn from_array(values: &[f64], at: usize) -> Result<Self> {
        match *values {
            [a, b, c, d, e, f] => Self::new(vec![a, b, 0., c, d, 0., e, f, 1.], at),
            _ if values.len() == 16 => Self::new(values.to_vec(), at),
            _ => Err(type_error(at, "matrix expects an array of 6 or 16 numbers")),
        }
    }
    pub fn order(&self) -> usize {
        if self.values.len() == 9 {
            3
        } else {
            4
        }
    }

    pub fn affine2d(&self, at: usize) -> Result<[f64; 6]> {
        let v = &self.values;
        if v.len() != 9 || v[2] != 0. || v[5] != 0. || v[8] != 1. {
            return Err(Error::new(
                at,
                "E_SVG_VALUE",
                "A 2D transform requires a 2D affine matrix",
            ));
        }
        Ok([v[0], v[1], v[3], v[4], v[6], v[7]])
    }
    pub fn svg(&self, at: usize) -> Result<String> {
        Ok(format!(
            "matrix({})",
            self.affine2d(at)?.map(decimal).join(" ")
        ))
    }
    fn column(&self, v: &[f64], at: usize) -> Result<Vec<f64>> {
        let n = self.order();
        let mut out = Vec::with_capacity(n);
        for r in 0..n {
            let mut sum = self.values[r] * v[0];
            for (j, &val) in v.iter().enumerate().skip(1) {
                sum += self.values[r + n * j] * val;
            }
            out.push(finite(sum, at)?);
        }
        Ok(out)
    }
    pub fn mul(&self, other: &Self, at: usize) -> Result<Self> {
        let n = self.order();
        if other.order() != n {
            return Err(type_error(
                at,
                "Matrix dimensions must match for multiplication",
            ));
        }
        let mut out = Vec::with_capacity(n * n);
        for col in other.values.chunks_exact(n) {
            out.extend(self.column(col, at)?);
        }
        Self::new(out, at)
    }
    pub fn transpose(&self) -> Self {
        let n = self.order();
        let mut values = self.values.clone();
        for i in 0..n {
            for j in 0..i {
                values.swap(n * i + j, n * j + i);
            }
        }
        Self { values }
    }
    pub fn inverse(&self, at: usize) -> Result<Self> {
        // Lift each row onto its own binary integer grid. Fraction-free
        // Gauss-Jordan distinguishes tiny scales from a singular matrix.
        let n = self.order();
        let mut rows = Vec::with_capacity(n);
        for i in 0..n {
            let ratios: Vec<_> = self.values[i..]
                .iter()
                .step_by(n)
                .map(|&v| BigRational::from_float(v).expect("finite matrix"))
                .collect();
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
                .ok_or_else(|| type_error(at, "Matrix is not invertible"))?;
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
                    .ok_or_else(|| {
                        type_error(at, "Inverse matrix exceeds the finite numeric range")
                    })?;
                out.push(v);
            }
        }
        Self::new(out, at)
    }

    pub fn parse(text: &str, at: usize) -> Result<Self> {
        Self::compose(&Self::commands(text, at)?, at)
    }

    pub fn commands(text: &str, at: usize) -> Result<Vec<(String, Vec<f64>)>> {
        static COMMAND: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^([A-Za-z][A-Za-z0-9]*)\s*\(([^()]*)\)\s*").unwrap());
        static NUM: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?").unwrap()
        });
        let text = text.trim();
        let mut out = vec![];
        if text == "none" {
            return Ok(out);
        }
        let mut tail = text;
        while !tail.is_empty() {
            let p = text.len() - tail.len() + 1;
            let m = COMMAND.captures(tail).ok_or_else(|| {
                svg_error(
                    at,
                    format!("Expected a valid SVG transform at character {p}"),
                )
            })?;
            let name = &m[1];
            let body = &m[2];
            let mut nums = body.trim_start();
            let mut args = vec![];
            let lengths: &[usize] = match name {
                "translate" | "scale" => &[1, 2],
                "rotate" => &[1, 3],
                "skewX" | "skewY" => &[1],
                "matrix" => &[6],
                _ => {
                    return Err(svg_error(
                        at,
                        format!(
                            "Unsupported transform {} at character {p}",
                            &name[..name.len().min(32)]
                        ),
                    ))
                }
            };
            while !nums.is_empty() {
                if lengths.last() == Some(&args.len()) {
                    return Err(svg_error(
                        at,
                        format!("Expected at most {} numbers", args.len()),
                    ));
                }
                let (s, n) = NUM
                    .find(nums)
                    .and_then(|m| {
                        m.as_str()
                            .parse::<f64>()
                            .ok()
                            .filter(|n| n.is_finite())
                            .map(|v| (m.end(), v))
                    })
                    .ok_or_else(|| {
                        svg_error(
                            at,
                            format!(
                                "Expected a finite number at character {}",
                                body.len() - nums.len() + 1
                            ),
                        )
                    })?;
                args.push(n);
                let rest = &nums[s..];
                nums = rest.trim_start();
                if let Some(rem) = nums.strip_prefix(',') {
                    nums = rem.trim_start();
                    if nums.is_empty() {
                        return Err(svg_error(at, "Unexpected trailing comma"));
                    }
                } else if !nums.is_empty() && nums.len() == rest.len() {
                    return Err(svg_error(at, "Separate numbers with whitespace or a comma"));
                }
            }
            if !lengths.contains(&args.len()) {
                let sizes = lengths
                    .iter()
                    .map(usize::to_string)
                    .collect::<Vec<_>>()
                    .join(" or ");
                return Err(svg_error(
                    at,
                    format!("Expected {sizes} numeric values, got {}", args.len()),
                ));
            }
            out.push((name.to_owned(), args));
            tail = &tail[m[0].len()..];
            if let Some(s) = tail.strip_prefix(',') {
                tail = s.trim_start();
                if tail.is_empty() {
                    return Err(svg_error(at, "Unexpected trailing comma"));
                }
            }
        }
        Ok(out)
    }

    pub fn compose(commands: &[(String, Vec<f64>)], at: usize) -> Result<Self> {
        let mut result = Self::default();
        for (name, args) in commands {
            let v = match (name.as_str(), args.as_slice()) {
                ("translate", [x, ..]) => [1., 0., 0., 1., *x, args.get(1).copied().unwrap_or(0.)],
                ("scale", [x, ..]) => [*x, 0., 0., *args.last().unwrap(), 0., 0.],
                ("matrix", [a, b, c, d, e, f]) => [*a, *b, *c, *d, *e, *f],
                ("rotate", [angle, ..]) => {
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
                _ => return Err(svg_error(at, format!("Invalid transform {name}"))),
            };
            result = Self::from_array(&v, at)
                .and_then(|m| result.mul(&m, at))
                .map_err(|e| svg_error(at, e.message))?;
        }
        Ok(result)
    }
}

impl Vm {
    pub(super) fn matrix_value(&mut self, args: &[Value], at: usize) -> Result<Value> {
        let [Array(a)] = args else {
            return Err(type_error(at, "matrix expects one array argument"));
        };
        self.charge(at, 16, 768)?;
        let a = a.borrow();
        if !matches!(a.len(), 6 | 16) {
            return Err(type_error(at, "matrix expects an array of 6 or 16 numbers"));
        }
        Ok(Value::Matrix(Rc::new(Matrix::from_array(
            &coords(&a, at)?,
            at,
        )?)))
    }
    pub(super) fn matrix_method(
        &mut self,
        v: &Value,
        name: &str,
        args: &[Value],
        at: usize,
    ) -> Result<Value> {
        let Value::Matrix(m) = v else { unreachable!() };
        if !args.is_empty() {
            return Err(type_error(at, format!("{name} takes no arguments")));
        }
        self.charge(at, if name == "T" { 16 } else { 128 }, 768)?;
        Ok(Value::Matrix(Rc::new(if name == "T" {
            m.transpose()
        } else {
            m.inverse(at)?
        })))
    }
    pub fn matrix_product(&mut self, left: &Value, right: &Value, at: usize) -> Result<Value> {
        let Value::Matrix(m) = left else {
            return Err(type_error(
                at,
                "Matrix multiplication requires a matrix on the left",
            ));
        };
        let n = m.order();
        let invalid = || {
            type_error(at,format!("Expected a matrix of the same size or a vector of length {} or {n} on the right",n-1))
        };
        let Array(v) = right else {
            self.charge(at, 64, 768)?;
            let Value::Matrix(b) = right else {
                return Err(invalid());
            };
            return Ok(Value::Matrix(Rc::new(m.mul(b, at)?)));
        };
        let v = v.borrow();
        self.charge(at, 16, 256)?;
        self.capacity(v.len(), at, v.len())?;
        if v.len() != n - 1 && v.len() != n {
            return Err(invalid());
        }
        let mut input = coords(&v, at)?;
        if input.len() != n {
            input.push(1.);
        }
        let mut out = m.column(&input, at)?;
        if v.len() != n {
            let w = out.pop().unwrap();
            if w == 0. {
                return Err(type_error(at,"The transformed point lies at infinity. Specify the homogeneous component w explicitly"));
            }
            for value in &mut out {
                *value = finite(*value / w, at)?;
            }
        }
        Ok(Value::array(out.into_iter().map(Num).collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_matrix_inverse() {
        let m = Matrix::from_array(&[2., 0., 0., 3., 5., 6.], 0).unwrap();
        assert_eq!(
            m.inverse(0).unwrap().affine2d(0).unwrap(),
            [0.5, 0., 0., 1. / 3., -2.5, -2.]
        );
        assert!(Matrix::from_array(&[1., 2., 2., 4., 1., 0.], 0)
            .unwrap()
            .inverse(0)
            .is_err());
        let tiny = Matrix::from_array(&[1e-300, 0., 0., 1e-300, 0., 0.], 0).unwrap();
        assert!(tiny.inverse(0).unwrap().values[0] > 1e299);
    }
    #[test]
    fn transform_order() {
        assert_eq!(
            Matrix::parse("translate(10 8) rotate(90),scale(2)", 0)
                .unwrap()
                .svg(0)
                .unwrap(),
            "matrix(0 2 -2 0 10 8)"
        );
        assert!(Matrix::parse("rotate(45 4)", 0).is_err());
        assert!(Matrix::parse("scale(1,)", 0).is_err());
    }
}
