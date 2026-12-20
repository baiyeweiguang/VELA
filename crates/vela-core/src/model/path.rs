//! Compile SVG paths to an arc-length index. Lines, curves and arcs retain
//! the original segment endpoints for exact boundaries and extrusion.
use super::path_commands::{Command, Commands};
use crate::{
    math::{norm, sincos},
    Error, Result, Vm,
};
use std::{
    f64::consts::TAU,
    ops::{Add, Mul, Sub},
};

#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Point(f64, f64);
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
    fn length(self) -> f64 {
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
struct Arc {
    axis: Point,
    initial: Point,
    rx: f64,
    ry: f64,
    angle: f64,
}

impl Arc {
    fn new(start: Point, end: Point, args: &[f64; 7], at: usize) -> Result<Self> {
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
            return Err(Error::new(
                at,
                "E_SVG_PATH",
                "Path2D arc exceeds the numeric range",
            ));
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
        Ok(Self {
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
enum Curve {
    Bezier { a: Point, b: Point, c: Point },
    Arc(Arc),
}

impl Curve {
    fn bezier(start: Point, end: Point, first: Point, second: Option<Point>) -> Self {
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

    fn turn(&self) -> Option<f64> {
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

    fn point(&self, start: Point, t: f64) -> Point {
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

    fn integral(&self, a: f64, b: f64) -> f64 {
        // Five-point Gauss-Lobatto includes both endpoints to detect turns
        // close to either end of an otherwise straight curve.
        let m = (a + b) / 2.;
        let d = (b - a) * (3_f64 / 7.).sqrt() / 2.;
        (b - a)
            * ((self.speed(a) + self.speed(b)) / 20.
                + (self.speed(m - d) + self.speed(m + d)) * (49. / 180.)
                + self.speed(m) * (16. / 45.))
    }

    fn parameter(&self, p: &Piece, fraction: f64) -> f64 {
        // Bracket Newton steps within this interval at cusps.
        let (mut low, mut high) = (p.a, p.b);
        let mut t = low + (high - low) * fraction;
        let target = fraction * p.length;
        for _ in 0..32 {
            let error = self.integral(p.a, t) - target;
            if error.abs() <= 1e-12 * p.length {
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

#[derive(Debug)]
struct Segment {
    start: Point,
    end: Point,
    curve: Option<Curve>,
}

#[derive(Debug)]
struct Piece {
    segment: usize,
    a: f64,
    b: f64,
    length: f64,
    total: f64,
}

#[derive(Debug)]
pub struct Path2D {
    pub source: String,
    first: Option<Point>,
    segments: Vec<Segment>,
    pieces: Vec<Piece>,
}

// Expand against the original geometry, before applying a point mapping.
// This also preserves the reflected handles of smooth segments.
#[derive(Default)]
pub(super) struct Cursor {
    current: Point,
    subpath: Point,
    control: Point,
    previous: u8,
}
impl Cursor {
    pub(super) fn expand(&mut self, cmd: &Command, at: usize) -> Result<Command> {
        let mut out = cmd.clone();
        let start = self.current;
        let origin = if cmd.relative {
            start
        } else {
            Point::default()
        };
        let args = cmd.args;
        let n = cmd.len;
        let end = match cmd.op {
            b'Z' => self.subpath,
            b'H' => Point(origin.0 + args[0], start.1),
            b'V' => Point(start.0, origin.1 + args[0]),
            _ => origin + Point(args[n - 2], args[n - 1]),
        };
        out.relative = false;
        out.op = match cmd.op {
            b'H' | b'V' => b'L',
            b'T' => b'Q',
            b'S' => b'C',
            op => op,
        };
        out.len = super::path_commands::coordinates(out.op).len();
        if out.op == b'M' {
            self.subpath = end;
        }
        if matches!(out.op, b'C' | b'Q') {
            let first = match cmd.op {
                b'Q' | b'C' => origin + Point(args[0], args[1]),
                _ if self.previous == out.op => start + (start - self.control),
                _ => start,
            };
            out.args[0] = first.0;
            out.args[1] = first.1;
            self.control = first;
            if out.op == b'C' {
                self.control = origin + Point(args[n - 4], args[n - 3]);
                out.args[2] = self.control.0;
                out.args[3] = self.control.1;
            }
        }
        if out.len > 0 {
            out.args[out.len - 2] = end.0;
            out.args[out.len - 1] = end.1;
        }
        if !out.args[..out.len].iter().all(|v| v.is_finite()) {
            return Err(Error::new(
                at,
                "E_SVG_PATH",
                "Path2D coordinates exceed the numeric range",
            ));
        }
        self.previous = out.op;
        self.current = end;
        Ok(out)
    }
}

impl Path2D {
    pub fn parse(vm: &mut Vm, data: &str, at: usize) -> Result<Self> {
        vm.charge(at, 1 + data.chars().count() / 8, 256)?;
        let mut path = Self {
            source: data.to_owned(),
            first: None,
            segments: Vec::new(),
            pieces: Vec::new(),
        };
        let mut cursor = Cursor::default();
        let mut commands = Commands::new(data, at);
        while let Some(command) = commands.next()? {
            vm.charge(at, 1 + command.len, 128)?;
            let start = cursor.current;
            let Command { op, args, .. } = cursor.expand(&command, at)?;
            let end = cursor.current;
            let curve = match op {
                b'M' => {
                    path.first.get_or_insert(end);
                    None
                }
                b'Q' | b'C' => Some(Curve::bezier(
                    start,
                    end,
                    Point(args[0], args[1]),
                    (op == b'C').then(|| Point(args[2], args[3])),
                )),
                b'A' if args[0] != 0. && args[1] != 0. && start != end => {
                    Some(Curve::Arc(Arc::new(start, end, &args, at)?))
                }
                _ => None,
            };
            if op != b'M' {
                let segment = path.segments.len();
                if let Some(curve) = &curve {
                    let turn = curve.turn();
                    vm.charge(at, if turn.is_some() { 10 } else { 5 }, 768)?;
                    let mut low = 0.;
                    for high in turn.into_iter().chain(std::iter::once(1.)) {
                        let integral = curve.integral(low, high);
                        path.subdivide(vm, at, curve, low, high, integral, 0)?;
                        low = high;
                    }
                } else {
                    path.append(vm, at, 0., 1., (end - start).length())?;
                }
                if path.pieces.last().is_some_and(|p| p.segment == segment) {
                    path.segments.push(Segment { start, end, curve });
                }
            }
        }
        Ok(path)
    }

    fn append(&mut self, vm: &mut Vm, at: usize, a: f64, b: f64, length: f64) -> Result<()> {
        let previous = self.total_length();
        let total = previous + length;
        if !total.is_finite() {
            return Err(Error::new(
                at,
                "E_SVG_PATH",
                "Path2D path length exceeds the numeric range",
            ));
        }
        if total > previous {
            vm.capacity(self.pieces.len() + 1, at, 1)?;
            vm.charge(at, 1, 192)?;
            self.pieces.push(Piece {
                segment: self.segments.len(),
                a,
                b,
                length,
                total,
            });
        }
        Ok(())
    }

    fn subdivide(
        &mut self,
        vm: &mut Vm,
        at: usize,
        curve: &Curve,
        a: f64,
        b: f64,
        length: f64,
        depth: u8,
    ) -> Result<()> {
        vm.charge(at, 10, 0)?;
        let m = (a + b) / 2.;
        let (left, right) = (curve.integral(a, m), curve.integral(m, b));
        if !length.is_finite() || !(left + right).is_finite() {
            return Err(Error::new(
                at,
                "E_SVG_PATH",
                "Path2D curve length exceeds the numeric range",
            ));
        }
        let ulp = f64::from_bits(length.to_bits() + 1) - length;
        if depth == 22 || (length - (left + right)).abs() <= (length * 1e-10).max(4. * ulp) {
            self.append(vm, at, a, m, left)?;
            self.append(vm, at, m, b, right)
        } else {
            self.subdivide(vm, at, curve, a, m, left, depth + 1)?;
            self.subdivide(vm, at, curve, m, b, right, depth + 1)
        }
    }

    pub fn total_length(&self) -> f64 {
        self.pieces.last().map_or(0., |p| p.total)
    }

    pub fn point_at_length(&self, distance: f64, at: usize) -> Result<[f64; 2]> {
        if !distance.is_finite() {
            return Err(Error::new(
                at,
                "E_TYPE",
                "getPointAtLength expects a finite distance",
            ));
        }
        let Some(mut p) = self.first else {
            return Err(Error::new(
                at,
                "E_TYPE",
                "getPointAtLength cannot sample an empty path",
            ));
        };
        let s = distance.min(self.total_length());
        if s > 0. {
            // Exact subpath boundaries belong to the preceding segment.
            let i = self.pieces.partition_point(|piece| piece.total < s);
            let piece = &self.pieces[i];
            let segment = &self.segments[piece.segment];
            let previous = if i == 0 { 0. } else { self.pieces[i - 1].total };
            let fraction = (s - previous) / (piece.total - previous);
            p = if fraction == 1. && piece.b == 1. {
                segment.end
            } else if let Some(curve) = &segment.curve {
                curve.point(segment.start, curve.parameter(piece, fraction))
            } else {
                segment.start + (segment.end - segment.start) * fraction
            };
            if !p.0.is_finite() || !p.1.is_finite() {
                return Err(Error::new(
                    at,
                    "E_SVG_PATH",
                    "Path2D sample coordinates exceed the numeric range",
                ));
            }
        }
        Ok([p.0, p.1])
    }

    pub(super) fn rings(
        &self,
        vm: &mut Vm,
        at: usize,
        mut emit: impl FnMut(&mut Vm, Vec<[f64; 2]>) -> Result<()>,
    ) -> Result<()> {
        vm.charge(at, self.source.chars().count() + self.pieces.len(), 0)?;
        let mut commands = Commands::new(&self.source, at);
        let mut count = 0_isize;
        let mut opened = false;
        while let Some(command) = commands.next()? {
            if (command.op == b'M') == opened {
                return Err(Error::new(
                    at,
                    "E_TYPE",
                    "Each SVG subpath in extrude must start with M and close with Z",
                ));
            }
            opened = command.op != b'Z';
            if !opened {
                count += 1;
            }
        }
        if opened || count == 0 {
            return Err(Error::new(
                at,
                "E_TYPE",
                "extrude requires SVG contours closed with Z",
            ));
        }
        // The integration index has many intervals per curve. Sample the
        // original segments once, keeping every exact corner.
        let mut ring = Vec::new();
        let mut previous = None;
        for piece in &self.pieces {
            if piece.b != 1. {
                continue;
            }
            let segment = &self.segments[piece.segment];
            if previous != Some(segment.start) {
                if !ring.is_empty() {
                    emit(vm, std::mem::take(&mut ring))?;
                }
                count -= 1;
            }
            let samples = if segment.curve.is_some() { 16 } else { 1 };
            vm.capacity(ring.len() + samples, at, samples)?;
            vm.charge(at, 8 * samples, 128 * samples)?;
            for i in 0..samples {
                let p = match &segment.curve {
                    Some(curve) if i > 0 => curve.point(segment.start, i as f64 / samples as f64),
                    _ => segment.start,
                };
                ring.push([p.0, -p.1]);
            }
            previous = Some(segment.end);
        }
        if count != 0 {
            return Err(Error::new(
                at,
                "E_TYPE",
                "An extrude subpath is degenerate or its contours touch",
            ));
        }
        emit(vm, ring)
    }
}
