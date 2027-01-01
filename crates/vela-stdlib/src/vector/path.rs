//! Planar segments and arc-length quadrature for paths and extrusion.
use crate::math::{norm, sincos};
use std::{
    f64::consts::TAU,
    ops::{Add, Mul, Sub},
};

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Point(pub f64, pub f64);
impl Add for Point {
    type Output = Point;
    fn add(self, rhs: Self) -> Self {
        Self(self.0 + rhs.0, self.1 + rhs.1)
    }
}
impl Sub for Point {
    type Output = Point;
    fn sub(self, rhs: Self) -> Self {
        Self(self.0 - rhs.0, self.1 - rhs.1)
    }
}
impl Mul<f64> for Point {
    type Output = Point;
    fn mul(self, k: f64) -> Self {
        Self(self.0 * k, self.1 * k)
    }
}

impl Point {
    pub fn length(self) -> f64 {
        if self.0.is_finite() && self.1.is_finite() {
            norm(self.0, self.1, 0.)
        } else {
            f64::INFINITY
        }
    }

    // Complex multiplication in the plane.
    fn rotate(self, axis: Point) -> Point {
        Point(
            self.0 * axis.0 - self.1 * axis.1,
            self.0 * axis.1 + self.1 * axis.0,
        )
    }

    // Real part of complex division, scaling the denominator to avoid
    // squaring very large or small control-point differences.
    fn ratio(self, axis: Point) -> f64 {
        if axis.0.abs() >= axis.1.abs() {
            let q = axis.1 / axis.0;
            (self.0 + self.1 * q) / (axis.0 + axis.1 * q)
        } else {
            let q = axis.0 / axis.1;
            (self.0 * q + self.1) / (axis.0 * q + axis.1)
        }
    }
}

#[derive(Debug)]
pub struct Arc {
    axis: Point,
    initial: Point,
    rx: f64,
    ry: f64,
    angle: f64,
}

impl Arc {
    pub fn new(start: Point, end: Point, args: &[f64; 7]) -> Option<Self> {
        let [rx, ry, degrees, large, sweep, _, _] = *args;
        // SVG endpoint-to-center conversion in unit-circle coordinates.
        // Eliminate the residual cosine at 90 degrees for very thin arcs.
        let axis = if degrees % 90. == 0. {
            if degrees % 180. == 0. {
                Point(1., 0.)
            } else {
                Point(0., 1.)
            }
        } else {
            let (s, c) = sincos(degrees.rem_euclid(360.).to_radians());
            Point(c, s)
        };
        let d = ((start - end) * 0.5).rotate(Point(axis.0, -axis.1));
        let mut rx = rx.abs();
        let mut ry = ry.abs();
        let chord = Point(d.0 / rx, d.1 / ry);
        let mut h = chord.length();
        if h == 0. || !h.is_finite() {
            return None;
        }
        let unit = Point(chord.0 / h, chord.1 / h);
        if h > 1. {
            rx *= h;
            ry *= h;
            h = 1.;
        }
        let offset = ((1. - h) * (1. + h)).sqrt();
        let initial = unit.rotate(Point(h, if large == sweep { -offset } else { offset }));
        let mut angle = 2. * h.asin();
        if large != 0. {
            angle = TAU - angle;
        }
        if sweep == 0. {
            angle = -angle;
        }
        Some(Self {
            axis,
            initial,
            rx,
            ry,
            angle,
        })
    }

    fn tangent(&self, s: f64, c: f64) -> Point {
        let p = self.initial.rotate(Point(c, s));
        Point(-self.rx * p.1, self.ry * p.0)
    }
}

#[derive(Debug)]
pub enum Curve {
    Bezier { a: Point, b: Point, c: Point },
    Arc(Arc),
}

impl Curve {
    pub fn bezier(start: Point, end: Point, first: Point, second: Option<Point>) -> Self {
        let u = first - start;
        if let Some(second) = second {
            let v = second - first;
            Self::Bezier {
                a: (end - second - v) - (v - u),
                b: (v - u) * 3.,
                c: u * 3.,
            }
        } else {
            Self::Bezier {
                a: Point::default(),
                b: end - first - u,
                c: u * 2.,
            }
        }
    }

    pub fn turn(&self) -> Option<f64> {
        // A collinear cubic can reverse twice between quadrature nodes.
        // Split where the second derivative is smallest, between the turns.
        if let Self::Bezier { a, b, .. } = self {
            if *a != Point::default() {
                let t = -b.ratio(*a) / 3.;
                if t > 0. && t < 1. {
                    return Some(t);
                }
            }
        }
        None
    }

    pub fn point(&self, start: Point, t: f64) -> Point {
        match self {
            Self::Bezier { a, b, c } => start + ((*a * t + *b) * t + *c) * t,
            Self::Arc(arc) => {
                // Use a chord from the exact start to avoid subtracting a
                // distant ellipse center.
                let (s, c) = sincos(arc.angle * t * 0.5);
                start + (arc.tangent(s, c) * (2. * s)).rotate(arc.axis)
            }
        }
    }

    fn speed(&self, t: f64) -> f64 {
        match self {
            Self::Bezier { a, b, c } => ((*a * 3. * t + *b * 2.) * t + *c).length(),
            Self::Arc(arc) if arc.rx == arc.ry => arc.rx * arc.angle.abs(),
            Self::Arc(arc) => {
                let (s, c) = (arc.angle * t).sin_cos();
                arc.tangent(s, c).length() * arc.angle.abs()
            }
        }
    }

    pub fn integral(&self, a: f64, b: f64) -> f64 {
        // Five-point Gauss-Lobatto includes both endpoints to detect turns
        // close to either end of an otherwise straight curve.
        let m = (a + b) / 2.;
        let d = (b - a) * (3_f64 / 7.).sqrt() / 2.;
        (b - a)
            * ((self.speed(a) + self.speed(b)) / 20.
                + (self.speed(m - d) + self.speed(m + d)) * (49. / 180.)
                + self.speed(m) * (16. / 45.))
    }

    pub fn parameter(&self, a: f64, b: f64, length: f64, fraction: f64) -> f64 {
        // Bracket Newton steps within this interval at cusps.
        let (mut low, mut high) = (a, b);
        let mut t = low + (high - low) * fraction;
        let target = fraction * length;
        for _ in 0..32 {
            let error = self.integral(a, t) - target;
            if error.abs() <= 1e-12 * length {
                break;
            }
            if error < 0. {
                low = t;
            } else {
                high = t;
            }
            let slope = self.speed(t);
            let guess = if slope != 0. { t - error / slope } else { low };
            t = if guess > low && guess < high {
                guess
            } else {
                (low + high) / 2.
            };
        }
        t
    }
}

#[derive(Debug, Clone, Copy, serde::Serialize, PartialEq)]
pub enum Verb {
    Move(f64, f64),
    Line(f64, f64),
    Quad(f64, f64, f64, f64),
    Cubic(f64, f64, f64, f64, f64, f64),
    Close,
}
impl Verb {
    /// Borrow all control points in command order without allocating a path.
    pub fn visit<T>(&self, f: impl FnOnce(char, &[[f64; 2]]) -> T) -> T {
        match *self {
            Self::Move(x, y) => f('M', &[[x, y]]),
            Self::Line(x, y) => f('L', &[[x, y]]),
            Self::Quad(a, b, x, y) => f('Q', &[[a, b], [x, y]]),
            Self::Cubic(a, b, c, d, x, y) => f('C', &[[a, b], [c, d], [x, y]]),
            Self::Close => f('Z', &[]),
        }
    }
}
