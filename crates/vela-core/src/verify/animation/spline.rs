//! SVG keySplines describe progress y as a function of time x on a cubic
//! Bézier. Both coordinates are monotone for controls in the unit square:
//! their derivatives are convex combinations of the four extreme cases
//! (controls 00, 01, 10, 11), all nonnegative, even for crossed controls.
use super::*;

#[derive(Clone, PartialEq)]
pub(in crate::verify) struct Spline([Q; 4]);

pub(in crate::verify) fn read(a: &Node, n: usize) -> Check<Vec<Spline>> {
    match get(a, "calcMode") {
        "" | "linear" if !a.attrs.contains_key("keySplines") => return Ok(vec![]),
        "spline" => (),
        _ => return Err("Expected linear or spline SVG keyframes".into()),
    }
    let curves = get(a, "keySplines")
        .split(';')
        .take(n)
        .map(|s| {
            let controls = numbers(s)?;
            if controls.len() != 4 || controls.iter().any(|v| *v < int(0) || *v > int(1)) {
                return Err("Expected four keySplines controls in [0,1]".into());
            }
            Ok(Spline(controls.try_into().unwrap()))
        })
        .collect::<Check<Vec<_>>>()?;
    if curves.len() != n - 1 {
        return Err("Expected one keySpline per keyframe interval".into());
    }
    Ok(if curves.iter().all(Spline::identity) {
        vec![]
    } else {
        curves
    })
}

impl Spline {
    fn identity(&self) -> bool {
        self.0[0] == self.0[1] && self.0[2] == self.0[3]
    }

    fn value(&self, axis: usize, t: &Q) -> Q {
        let s = Q::one() - t;
        t * (int(3) * &s * (&s * &self.0[axis] + t * &self.0[axis + 2]) + t * t)
    }

    // Bound the inverse parameter on a fixed dyadic grid. Compare the cubic
    // with the target by integer arithmetic, with no float root or tolerance.
    fn inverse(&self, x: &Q, fuel: &mut usize) -> Check<Range> {
        if x.is_zero() || x.is_one() {
            return Ok(Range::point(x.clone()));
        }
        const N: u64 = 1 << 44;
        charge(fuel, 44)?;
        let [a, _, b, _] = &self.0;
        let denom = a.denom() * b.denom() * x.denom();
        let scale = |v: &Q| v.numer() * (&denom / v.denom());
        let (p, q) = (scale(a) * 3u8, scale(b) * 3u8);
        let target = scale(x) * N * N * N;
        let (mut lo, mut hi) = (0, N);
        while lo + 1 < hi {
            let mid = (lo + hi) / 2;
            let s = N - mid;
            let v = ((&p * s + &q * mid) * s + &denom * mid * mid) * mid;
            match v.cmp(&target) {
                std::cmp::Ordering::Equal => return Ok(Range::point(int(mid) / int(N))),
                std::cmp::Ordering::Less => lo = mid,
                std::cmp::Ordering::Greater => hi = mid,
            }
        }
        Ok(Range {
            lo: int(lo) / int(N),
            hi: int(hi) / int(N),
        })
    }

    fn slope(&self, t: &Range) -> Check<Range> {
        let [x1, y1, x2, y2] = &self.0;
        if t.hi.is_zero() || t.lo.is_one() {
            // The first noncoincident control gives the one-sided tangent,
            // including a zero first derivative at an endpoint.
            let pairs = if t.hi.is_zero() {
                [(x1.clone(), y1.clone()), (x2.clone(), y2.clone())]
            } else {
                [(int(1) - x2, int(1) - y2), (int(1) - x1, int(1) - y1)]
            };
            for (x, y) in pairs {
                if !x.is_zero() {
                    return Range::point(y / x).bounded();
                }
                if !y.is_zero() {
                    return Err("Unbounded spline velocity".into());
                }
            }
            return Ok(scalar(1));
        }
        let s = scalar(1).op("-", t)?;
        let derivative = |a: &Q, b: &Q| -> Check<Range> {
            // Common factor 3 cancels in dy/dx.
            s.op("^", &scalar(2))?
                .op("*", &Range::point(a.clone()))?
                .op(
                    "+",
                    &s.op("*", t)?.op("*", &Range::point(int(2) * (b - a)))?,
                )?
                .op(
                    "+",
                    &t.op("^", &scalar(2))?.op("*", &Range::point(int(1) - b))?,
                )
        };
        let dx = derivative(x1, x2)?;
        if dx.lo <= int(0) {
            return Err("Singular spline time derivative".into());
        }
        derivative(y1, y2)?.op("/", &dx)
    }
}

/// Progress and derivative with respect to a single normalized segment.
pub(in crate::verify) fn progress(
    curve: Option<&Spline>,
    x: Q,
    moving: bool,
    fuel: &mut usize,
) -> Check<(Range, Range)> {
    let Some(curve) = curve.filter(|s| !s.identity()) else {
        return Ok((Range::point(x), scalar(i32::from(moving))));
    };
    let t = curve.inverse(&x, fuel)?;
    let y = Range {
        lo: curve.value(1, &t.lo),
        hi: curve.value(1, &t.hi),
    }
    .bounded()?;
    let slope = if moving { curve.slope(&t)? } else { scalar(0) };
    Ok((y, slope))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rational_enclosures_cover_non_dyadic_inverse_and_rate() {
        // x=t³, y=1-(1-t)³ at t=1/3. No dyadic midpoint is the root.
        let curve = Spline([int(0), int(1), int(0), int(1)]);
        let mut fuel = 200;
        let (y, rate) = progress(Some(&curve), int(1) / int(27), true, &mut fuel).unwrap();
        for (r, v) in [(y, int(19) / int(27)), (rate, int(4))] {
            assert!(r.lo < v && v < r.hi);
            assert!(r.hi - r.lo < int(1) / int(10).pow(10));
        }
        assert!(progress(Some(&curve), int(1) / int(27), false, &mut 0).is_err());
    }

    #[test]
    fn crossed_controls_and_stationary_time() {
        let half = int(1) / int(2);
        let vertical = Spline([int(1), int(0), int(0), int(1)]);
        let mut fuel = 200;
        assert_eq!(
            progress(Some(&vertical), half.clone(), false, &mut fuel)
                .unwrap()
                .0,
            Range::point(half.clone())
        );
        assert!(progress(Some(&vertical), half.clone(), true, &mut fuel).is_err());
        // The common zero cancels exactly when x and y are the same cubic.
        let identity = Spline([int(1), int(1), int(0), int(0)]);
        assert_eq!(
            progress(Some(&identity), half.clone(), true, &mut fuel).unwrap(),
            (Range::point(half), scalar(1))
        );
    }
}
