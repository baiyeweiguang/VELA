use super::*;
const BINS: usize = 32;

// Each span is a quadratic or cubic Bezier. De Casteljau evaluation keeps
// interpolation local even for a small curve far from the origin.
#[derive(Debug)]
struct Span {
    a: V3,
    b: V3,
    c: V3,
    d: V3,
    quadratic: bool,
}

impl Span {
    fn point(&self, t: f64) -> V3 {
        let ab = lerp(self.a, self.b, t);
        let bc = lerp(self.b, self.c, t);
        let abc = lerp(ab, bc, t);
        if self.quadratic {
            abc
        } else {
            lerp(abc, lerp(bc, lerp(self.c, self.d, t), t), t)
        }
    }

    fn derivative(&self, t: f64) -> V3 {
        let ab = sub(self.b, self.a);
        let bc = sub(self.c, self.b);
        let first = lerp(ab, bc, t);
        if self.quadratic {
            mul(first, 2.)
        } else {
            mul(lerp(first, lerp(bc, sub(self.d, self.c), t), t), 3.)
        }
    }

    fn tangent<M: Model>(&self, ctx: &M, t: f64) -> Result<V3, M::Error> {
        let v = self.derivative(t);
        if v != [0.; 3] {
            return ctx.unit(v);
        }
        // A repeated end handle has zero derivative. Use the first nonzero
        // one-sided derivative, including a cubic with three equal handles.
        let v = if t == 0. {
            if self.c == self.a {
                sub(self.d, self.a)
            } else {
                sub(self.c, self.a)
            }
        } else if t == 1. {
            if self.quadratic {
                sub(self.c, self.a)
            } else if self.d == self.b {
                sub(self.d, self.a)
            } else {
                sub(self.d, self.b)
            }
        } else {
            let first = sub(sub(self.c, self.b), sub(self.b, self.a));
            let second = sub(sub(self.d, self.c), sub(self.c, self.b));
            let v = if self.quadratic {
                first
            } else {
                lerp(first, second, t)
            };
            if v == [0.; 3] {
                sub(second, first)
            } else {
                v
            }
        };
        ctx.unit(v)
    }

    // Isolate tangent reversals at cusps before applying five-point
    // Gauss-Legendre integration to the speed on a short interval.
    fn distance(&self, lo: f64, hi: f64, depth: usize) -> f64 {
        let mid = (lo + hi) * 0.5;
        let half = (hi - lo) * 0.5;
        let center = self.derivative(mid);
        let left = self.derivative(lo);
        let right = self.derivative(hi);
        if depth < 16
            && (dot(left, right) < 0. || dot(left, center) < 0. || dot(center, right) < 0.)
        {
            return self.distance(lo, mid, depth + 1) + self.distance(mid, hi, depth + 1);
        }
        let pair =
            |x| length(self.derivative(mid - half * x)) + length(self.derivative(mid + half * x));
        half * (0.5688888888888889 * length(center)
            + 0.47862867049936647 * pair(0.5384693101056831)
            + 0.23692688505618908 * pair(0.906179845938664))
    }

    fn catmull(p: &[V3], i: usize, closed: bool) -> Self {
        // Centripetal knots prevent overshoot near closely spaced controls.
        let n = p.len();
        let a = p[i];
        let b = p[(i + 1) % n];
        let edge = sub(b, a);
        let h = length(edge).sqrt();
        let handle = |adjacent| {
            let k = length(adjacent).sqrt();
            add(mul(adjacent, h / k * (h / (h + k))), mul(edge, k / (h + k)))
        };
        let start = if !closed && i == 0 {
            edge
        } else {
            handle(sub(a, p[(i + n - 1) % n]))
        };
        let end = if !closed && i + 2 == n {
            edge
        } else {
            handle(sub(p[(i + 2) % n], b))
        };
        Self {
            a,
            b: add(a, mul(start, 1. / 3.)),
            c: sub(b, mul(end, 1. / 3.)),
            d: b,
            quadratic: false,
        }
    }
}

#[derive(Debug)]
struct Sample {
    distance: f64,
    tangent: V3,
    axis: V3,
}

impl Sample {
    fn carry<M: Model>(&self, ctx: &M, t: V3) -> Result<V3, M::Error> {
        // At a cusp, keep the previous X to avoid choosing an arbitrary
        // rotation axis or dividing by a vanishing 1 + cos(angle).
        if 1. + dot(self.tangent, t) < 1e-12 {
            ctx.unit(cross(t, cross(self.axis, t)))
        } else {
            transport_axis(ctx, self.axis, self.tangent, t)
        }
    }
}

struct Location<'a> {
    span: &'a Span,
    base: &'a Sample,
    t: f64,
}

impl Location<'_> {
    fn point<M: Model>(&self, ctx: &M) -> Result<V3, M::Error> {
        let p = self.span.point(self.t);
        if !p.iter().all(|x| x.abs() <= 1e24) {
            return Err(ctx.invalid("Curve sample exceeds the 3D coordinate range"));
        }
        Ok(p)
    }
}

#[derive(Debug)]
pub struct Curve {
    closed: bool,
    spans: Vec<Span>,
    samples: Vec<Sample>,
    twist: f64,
}

impl Curve {
    pub fn build<M: Model>(
        ctx: &mut M,
        bezier: bool,
        closed: bool,
        mut points: Vec<V3>,
    ) -> Result<Self, M::Error> {
        if closed && points.first() == points.last() {
            points.pop();
        }
        if closed && points.len() < 3 {
            return Err(
                ctx.invalid("A closed catmullRom curve requires at least three control points")
            );
        }
        if bezier && points.iter().all(|p| *p == points[0]) {
            return Err(ctx.invalid("Curve length must be positive"));
        }

        let n = if bezier {
            1
        } else {
            points.len() - usize::from(!closed)
        };
        ctx.charge(32 * n * BINS, 128 * n + 64 * (n * BINS + 1))?;
        let mut spans = Vec::with_capacity(n);
        let mut samples = Vec::with_capacity(n * BINS + 1);
        if !bezier && (0..n).any(|i| points[i] == points[(i + 1) % points.len()]) {
            return Err(ctx.invalid("Adjacent catmullRom control points cannot coincide"));
        }
        for i in 0..n {
            if i != 0 && i % 32 == 0 {
                ctx.charge(0, 0)?;
            }
            let span = if bezier {
                Span {
                    a: points[0],
                    b: points[1],
                    c: points[2],
                    d: points[points.len() - 1],
                    quadratic: points.len() == 3,
                }
            } else {
                Span::catmull(&points, i, closed)
            };
            if i == 0 {
                let tangent = span.tangent(ctx, 0.)?;
                samples.push(Sample {
                    distance: 0.,
                    tangent,
                    axis: first_axis(ctx, tangent)?,
                });
            }
            for j in 1..=BINS {
                let hi = j as f64 / BINS as f64;
                let prev = &samples[samples.len() - 1];
                let distance = prev.distance + span.distance((j - 1) as f64 / BINS as f64, hi, 0);
                let tangent = span.tangent(ctx, hi)?;
                samples.push(Sample {
                    distance,
                    tangent,
                    axis: prev.carry(ctx, tangent)?,
                });
            }
            spans.push(span);
        }
        let last = &samples[samples.len() - 1];
        if last.distance <= 0. || last.distance.is_nan() {
            return Err(ctx.invalid("Curve length must be positive"));
        }
        let mut twist = 0.;
        if closed {
            let start = &samples[0];
            let end = last.carry(ctx, start.tangent)?;
            twist = dot(start.tangent, cross(end, start.axis)).atan2(dot(end, start.axis));
        }
        Ok(Self {
            closed,
            spans,
            samples,
            twist,
        })
    }

    fn locate(&self, u: f64) -> Location<'_> {
        if u == 0. || (self.closed && u == 1.) {
            return Location {
                span: &self.spans[0],
                base: &self.samples[0],
                t: 0.,
            };
        }
        let last = &self.samples[self.samples.len() - 1];
        if u == 1. {
            return Location {
                span: &self.spans[self.spans.len() - 1],
                base: last,
                t: 1.,
            };
        }
        let goal = u * last.distance;
        let bin = self.samples[1..].partition_point(|s| s.distance < goal);
        let base = &self.samples[bin];
        let upper = &self.samples[bin + 1];
        let span = &self.spans[bin / BINS];
        let start = (bin % BINS) as f64 / BINS as f64;
        let wanted = goal - base.distance;
        let width = upper.distance - base.distance;
        if wanted <= 0. {
            return Location {
                span,
                base,
                t: start,
            };
        }
        let mut lo = start;
        let mut hi = start + 1. / BINS as f64;
        if wanted == width {
            return Location {
                span,
                base: upper,
                t: hi,
            };
        }
        let mut t = start + wanted / width / BINS as f64;
        // Bracket Newton steps so the inversion stays in this bin even
        // when repeated handles cause the speed to approach zero.
        for _ in 0..16 {
            let diff = span.distance(start, t, 0) - wanted;
            if diff.abs() <= width * 1e-14 {
                break;
            }
            if diff > 0. {
                hi = t;
            } else {
                lo = t;
            }
            let speed = length(span.derivative(t));
            let next = if speed > 0. { t - diff / speed } else { lo };
            t = if lo < next && next < hi {
                next
            } else {
                (lo + hi) * 0.5
            };
        }
        Location { span, base, t }
    }

    pub fn spaced<M: Model>(&self, ctx: &mut M, n: usize) -> Result<Vec<V3>, M::Error> {
        ctx.capacity(3.max(n + 1), 0)?;
        ctx.charge(128 * (n + 1), 192 * (n + 1))?;
        let mut result = Vec::with_capacity(n + 1);
        for i in 0..=n {
            if i != 0 && i % 128 == 0 {
                ctx.charge(0, 0)?;
            }
            result.push(self.locate(i as f64 / n as f64).point(ctx)?);
        }
        Ok(result)
    }
    pub fn length(&self) -> f64 {
        self.samples.last().unwrap().distance
    }
    pub fn point<M: Model>(&self, ctx: &M, u: f64) -> Result<V3, M::Error> {
        self.locate(u).point(ctx)
    }
    pub fn tangent<M: Model>(&self, ctx: &M, u: f64) -> Result<V3, M::Error> {
        let loc = self.locate(u);
        loc.span.tangent(ctx, loc.t)
    }
    pub fn frame<M: Model>(&self, ctx: &M, u: f64) -> Result<[V3; 4], M::Error> {
        let loc = self.locate(u);
        let t = loc.span.tangent(ctx, loc.t)?;
        let twist = if self.closed && u == 1. {
            0.
        } else {
            self.twist * u
        };
        let x = twist_axis(loc.base.carry(ctx, t)?, t, twist);
        Ok([x, cross(t, x), t, loc.point(ctx)?])
    }
}
