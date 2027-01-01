//! Reproducible binary64 math shared by the VM, audio graph and 3D engine.
pub mod matrix;
pub mod number;

use std::sync::OnceLock;

/// Indexed SplitMix64 draw in [0, 1), shared by seed() and white noise.
pub fn random(seed: u64, position: u64) -> f64 {
    let mut z = seed.wrapping_add(position.wrapping_mul(0x9e3779b97f4a7c15));
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
}

/// Compensated Euclidean length. Scale by a power of two before squaring
/// and carry the rounding residual through the final square root.
pub fn norm(x: f64, y: f64, z: f64) -> f64 {
    let largest = x.abs().max(y.abs()).max(z.abs());
    if largest == 0.0 || !largest.is_finite() {
        return largest;
    }
    let (_, exponent) = libm::frexp(largest);
    let (mut hi, mut lo) = (1., 0.);
    for value in [x, y, z] {
        let v = libm::ldexp(value, -exponent);
        let square = v * v;
        let sum = hi + square;
        lo += (hi - sum) + square;
        lo += v.mul_add(v, -square);
        hi = sum;
    }
    hi -= 1.;
    let root = (hi + lo).sqrt();
    let residual = (-root).mul_add(root, hi) + lo;
    libm::ldexp(root + residual / (2. * root), exponent)
}

// Signed little-endian two's-complement Q32.160. The intermediate products
// use twice the fractional precision.
type Fixed = [u32; 6];
const ONE: Fixed = [0, 0, 0, 0, 0, 1];
const HALF_PI: Fixed = [
    0x52049c11, 0x01b839a2, 0x898cc517, 0x42d18469, 0x921fb544, 1,
];
const WIDE_LIMIT: f64 = 16777216.0;

fn negative<const N: usize>(v: &[u32; N]) -> bool {
    v[N - 1] >> 31 != 0
}
fn negate<const N: usize>(mut v: [u32; N]) -> [u32; N] {
    let mut carry = 1u64;
    for x in &mut v {
        carry += u64::from(!*x);
        *x = carry as u32;
        carry >>= 32;
    }
    v
}
fn add<const N: usize>(mut a: [u32; N], b: [u32; N]) -> [u32; N] {
    let mut carry = 0u64;
    for (x, y) in a.iter_mut().zip(b) {
        carry += u64::from(*x) + u64::from(y);
        *x = carry as u32;
        carry >>= 32;
    }
    a
}
fn product<const N: usize>(a: &[u32], b: &[u32]) -> [u32; N] {
    debug_assert_eq!(N, a.len() + b.len());
    let mut out = [0; N];
    for (i, &x) in a.iter().enumerate() {
        if x == 0 {
            continue;
        }
        let mut carry = 0u64;
        for (j, &y) in b.iter().enumerate() {
            carry += u64::from(x) * u64::from(y) + u64::from(out[i + j]);
            out[i + j] = carry as u32;
            carry >>= 32;
        }
        out[i + b.len()] = carry as u32;
    }
    out
}

fn fixed(value: f64) -> Fixed {
    let mut out = [0; 6];
    let mut f = value.abs();
    for word in out.iter_mut().rev() {
        *word = f as u32;
        f = (f - f64::from(*word)) * 4294967296.;
        if f == 0. {
            break;
        }
    }
    if value < 0. {
        negate(out)
    } else {
        out
    }
}

fn low_bits(words: &[u32], bits: usize) -> bool {
    let i = bits / 32;
    words[i] & ((1 << (bits % 32)) - 1) != 0 || words[..i].iter().any(|&x| x != 0)
}

/// Match true division of Python integers by powers of two, rounding once.
fn number<const N: usize>(mut v: [u32; N], precision: i32) -> f64 {
    let sign = negative(&v);
    if sign {
        v = negate(v)
    }
    let Some(i) = v.iter().rposition(|&x| x != 0) else {
        return 0.;
    };
    let shift = (i * 32 + v[i].ilog2() as usize + 1).saturating_sub(53);
    let (j, n) = (shift / 32, shift % 32);
    let mut top = (u64::from(v[j]) | (u64::from(v[j + 1]) << 32)) >> n;
    if n > 0 && j + 2 < N {
        top |= u64::from(v[j + 2]) << (64 - n);
    }
    if shift > 0 {
        let guard = shift - 1;
        if v[guard / 32] >> (guard % 32) & 1 != 0 && (top & 1 != 0 || low_bits(&v, guard)) {
            top += 1;
        }
    }
    let value = libm::ldexp(top as f64, shift as i32 - precision);
    if sign {
        -value
    } else {
        value
    }
}

fn series(x: Fixed) -> (Fixed, Fixed) {
    let neg = negative(&x);
    let mag = if neg { negate(x) } else { x };
    let square = product::<10>(&mag[..5], &mag[..5]);
    let evaluate = |sine: bool| {
        let mut sign = sine && neg;
        let mut sum = if sine { x } else { ONE };
        let mut term = if sine { mag } else { ONE };
        let mut order = u64::from(sine);
        while term[0] > 1 || term[1..].iter().any(|&w| w != 0) {
            order += 2;
            let den = order * (order - 1);
            let p = product::<16>(&term, &square);
            let mut rem = 0;
            term[5] = 0;
            for i in (0..5).rev() {
                let dividend = (rem << 32) | u64::from(p[i + 10]);
                term[i] = (dividend / den) as u32;
                rem = dividend % den;
            }
            // The reference floors signed integers at both divisions.
            if sign && (rem != 0 || low_bits(&p, 320)) {
                term = add(term, [1, 0, 0, 0, 0, 0]);
            }
            sign = !sign;
            sum = add(sum, if sign { negate(term) } else { term });
        }
        sum
    };
    (evaluate(true), evaluate(false))
}

fn combine(base: Fixed, slope: Fixed, delta: Fixed, versine: f64) -> f64 {
    let head = number(base, 160);
    let correction = number(add(base, negate(fixed(head))), 160) - head * versine;
    let c = fixed(correction);
    let mut residual = [0; 12];
    residual[5..11].copy_from_slice(&c);
    if negative(&c) {
        residual[11] = u32::MAX;
    }
    let sign = negative(&slope) != negative(&delta);
    let mag = |n: Fixed| if negative(&n) { negate(n) } else { n };
    let p = product::<12>(&mag(slope), &mag(delta));
    head + number(add(residual, if sign { negate(p) } else { p }), 320)
}

// Each 1/128-radian anchor keeps its exact value and the residual after
// rounding to binary64. Only initialize the anchors a program actually uses.
struct Anchor {
    exact: Fixed,
    head: f64,
    tail: f64,
}

impl Anchor {
    fn new(exact: Fixed) -> Self {
        let head = number(exact, 160);
        let tail = number(add(exact, negate(fixed(head))), 160);
        Self { exact, head, tail }
    }
}

// HI and MID have at most 33 significant bits. Multiplication by the
// 16-bit quadrant and addition of a grid point to q*HI are exact.
const HI: f64 = f64::from_bits(0x3ff921fb54400000);
const MID: f64 = f64::from_bits(0x3dd0b4611a600000);
const LO: f64 = f64::from_bits(0x3ba3198a2e037073);

fn two_sum(x: f64, y: f64) -> (f64, f64) {
    let s = x + y;
    let b = s - x;
    (s, (x - (s - b)) + (y - b))
}

struct Reduced {
    q: f64,
    y: f64,
    index: f64,
    d: f64,
    de: f64,
}

#[inline(always)]
fn reduce(a: f64, q: f64) -> Reduced {
    // Omission of q*LO and rounding y cost less than 3e-16 in total.
    // Avoid the reference's grid-selection and direct-series boundaries.
    let y = (a - q * HI) - q * MID;
    let index = (y * 128.).round_ties_even();
    let center = index / 128.;
    // a-(q*HI+center) is exact by Sterbenz (or center and q are
    // both zero). Carry both subtraction residuals. HI+MID+LO differs
    // from HALF_PI by less than 1.1e-37. Including the two low-term
    // roundoffs the residual of d+de is below 1e-30.
    let (h, rem) = two_sum(a - (q * HI + center), -q * MID);
    let (d, de) = two_sum(h, rem - q * LO);
    Reduced { q, y, index, d, de }
}

impl Reduced {
    fn bounded(&self) -> bool {
        self.q < 65536.
            && (self.y - self.index / 128.).abs() < 1. / 256. - 1e-14
            && (self.y.abs() - 0.125).abs() > 1e-14
    }
}

#[derive(Clone, Copy)]
struct Point {
    head: f64,
    tail: f64,
}

fn points(index: i32) -> (Point, Point) {
    let (u, v) = anchors(index);
    (
        Point {
            head: u.head,
            tail: u.tail,
        },
        Point {
            head: v.head,
            tail: v.tail,
        },
    )
}

// The bounded and wide reductions share this rounding check. For a grid
// boundary use exactly the index chosen by the fixed-point reduction.
#[inline(always)]
fn interpolate(index: i32, d: f64, de: f64, grid: bool) -> Option<(f64, f64)> {
    let (s, c, ok) = estimate::<false>(d, de, points(index), grid, index == 0);
    ok.then_some((s, c))
}

// Interval endpoints must round to the same binary64 at each rounding
// point of the Q160 reference, including the sign of zero.
#[inline(always)]
fn estimate<const PACKED: bool>(
    d: f64,
    de: f64,
    (u, v): (Point, Point),
    grid: bool,
    zero: bool,
) -> (f64, f64, bool) {
    let same = |x: f64, y: f64| x.to_bits() == y.to_bits();
    // |d| <= 1/256. Taylor tails for sin and 1-cos are at most
    // |d|^9/9! and |d|^8/8!. The sine tail is below 6e-28. Propagating
    // de through the cubic and rounding its operations costs less than
    // 16 eps |d|^3. The cosine tail is below eps d^2. Scalar uses 32 eps d^2
    // for its evaluation, products and correction sums below. The 1e-26
    // floor also covers all Q160 truncations and second-order roundoff
    // (terms of order eps^2 from the split anchors).
    let z = d * d;
    // The paired ARM64 kernel uses NEON FMAs only inside the enclosure.
    // The scalar path also serves machines without hardware FMA.
    let (t, loss) = if PACKED {
        let sin = z.mul_add(z.mul_add(-1. / 5040., 1. / 120.), -1. / 6.);
        let cos = z.mul_add(z.mul_add(1. / 720., -1. / 24.), 0.5);
        ((d * z).mul_add(sin, de), z * cos)
    } else {
        (
            de + (d * z) * (-1. / 6. + z * (1. / 120. - z / 5040.)),
            z * (0.5 + z * (-1. / 24. + z / 720.)),
        )
    };
    let e = z * (32. * f64::EPSILON) + 1e-26;
    // combine rounds sin(offset) before using the slope. Direct series
    // instead requires the unrounded d+t until the final addition.
    let et = z * d.abs() * (16. * f64::EPSILON) + 2e-27;
    let delta = if grid || zero { d + (t - et) } else { d };
    let valid = !(grid || zero) | same(delta, d + (t + et));
    if zero {
        let c = 1. - (loss - e);
        return (delta, c, valid & same(c, 1. - (loss + e)));
    }
    let adjust = |b: Point, s: Point, delta: f64, tail: f64| {
        // For a small base, charging the full cosine error causes many
        // unnecessary Q160 replays. With eps = 2^-52, de contributes
        // <= eps*z to versine, squaring and the Horner steps <= eps*z,
        // and the Taylor tail and reference rounding <= eps*z together.
        // All scale by |base|. Allow another 5 eps*z*|base| for forming
        // the two corrections and low sums (each of size <= z*|base|/2
        // plus O(eps) terms). et bounds the unrounded sine error on the
        // direct path. The floor absorbs split-anchor and Q160 errors.
        let e = if PACKED {
            (8. * f64::EPSILON * z).mul_add(b.head.abs(), et + 1e-26)
        } else {
            e
        };
        if PACKED && grid {
            // combine rounds the corrected product once, then adds
            // the anchor. Fuse only that inner product, at both bounds.
            let correction = s.tail.mul_add(delta, (-b.head).mul_add(loss, b.tail));
            let a = b.head + s.head.mul_add(delta, correction - e);
            return (a, same(a, b.head + s.head.mul_add(delta, correction + e)));
        }
        let p = s.head * delta;
        // Recover the exact product residual, then enclose the remaining
        // correction. Its magnitude is O(d^2 + eps), so all first-order
        // error from this point is covered by e.
        let residual = s.head.mul_add(delta, -p) + s.tail * delta + (b.tail - b.head * loss);
        if grid {
            let a = b.head + (p + (residual - e));
            (a, same(a, b.head + (p + (residual + e))))
        } else {
            // Nonzero anchor heads exceed |p|. FastTwoSum preserves
            // the residual before adding the low sine term.
            let hi = b.head + p;
            let low = ((p - (hi - b.head)) + residual) + s.head * tail;
            let a = hi + (low - e);
            (a, same(a, hi + (low + e)))
        }
    };
    let (s, a) = adjust(u, v, delta, t);
    let (c, b) = adjust(v, u, -delta, -t);
    (s, c, valid & a & b)
}

fn anchors(index: i32) -> &'static (Anchor, Anchor) {
    static GRID: [OnceLock<(Anchor, Anchor)>; 203] = [const { OnceLock::new() }; 203];
    GRID[(index + 101) as usize].get_or_init(|| {
        let (s, c) = series(fixed(f64::from(index) / 128.));
        (Anchor::new(s), Anchor::new(c))
    })
}

fn reduced_pair(x: Fixed, fast: bool) -> (f64, f64) {
    let index = number(x, 153).round_ties_even() as i32;
    let direct = || {
        let (s, c) = series(x);
        (number(s, 160), number(c, 160))
    };
    if index == 0 {
        return direct();
    }
    let center = fixed(f64::from(index) / 128.);
    let offset = add(x, negate(center));
    let mag = if negative(&x) { negate(x) } else { x };
    let grid = mag[4] >= 1 << 29;
    if fast {
        let d = number(offset, 160);
        let de = number(add(offset, negate(fixed(d))), 160);
        if let Some(pair) = interpolate(index, d, de, grid) {
            return pair;
        }
    }
    if !grid {
        return direct();
    }
    let (u, v) = anchors(index);
    let (sd, cd) = series(offset);
    let delta = fixed(number(sd, 160));
    let versine = number(add(ONE, negate(cd)), 160);
    (
        combine(u.exact, v.exact, delta, versine),
        combine(v.exact, negate(u.exact), delta, versine),
    )
}

/// Fixed-size range reduction for the audio and geometry kernels.
#[inline]
pub fn sincos(angle: f64) -> (f64, f64) {
    let a = angle.abs();
    if a < 1. / 134217728. {
        return (angle, 1.);
    }
    if a < WIDE_LIMIT {
        let q = (a / std::f64::consts::FRAC_PI_2).round_ties_even();
        let r = reduce(a, q);
        if r.bounded() {
            if let Some((s, c)) = interpolate(r.index as i32, r.d, r.de, r.y.abs() >= 0.125) {
                return rotate(angle, q as u32, s, c);
            }
        }
    }
    sincos_impl(angle, true)
}

// Split independent lanes into arithmetic, anchor lookup and checked
// rounding. Only the affected lane takes the original scalar slow path.
#[cfg(any(target_arch = "aarch64", test))]
#[doc(hidden)]
pub fn sincos_columns<const N: usize>(xs: &[f64; N]) -> ([f64; N], [f64; N]) {
    let (mut sin, mut cos) = ([0.; N], [0.; N]);
    sincos_into(xs, &mut sin, &mut cos);
    (sin, cos)
}

/// Write paired results straight to distinct map columns.
#[cfg(any(target_arch = "aarch64", test))]
#[doc(hidden)]
pub fn sincos_into<const N: usize>(xs: &[f64; N], sin: &mut [f64; N], cos: &mut [f64; N]) {
    const W: usize = 8;
    const {
        assert!(N.is_multiple_of(W));
    }

    for ((inp, s), c) in xs
        .chunks_exact(W)
        .zip(sin.chunks_exact_mut(W))
        .zip(cos.chunks_exact_mut(W))
    {
        // Keep fields contiguous so LLVM can vectorize the independent
        // range reductions and rounding checks across lanes.
        let mut qs = [0.; W];
        let mut ys = [0.; W];
        let mut ix = [0.; W];
        let mut d = [0.; W];
        let mut de = [0.; W];
        for j in 0..W {
            let a = inp[j].abs();
            let r = reduce(a, (a / std::f64::consts::FRAC_PI_2).round_ties_even());
            qs[j] = r.q;
            ys[j] = r.y;
            ix[j] = r.index;
            d[j] = r.d;
            de[j] = r.de;
        }
        let (mut uh, mut ul, mut vh, mut vl) = ([0.; W], [0.; W], [0.; W], [0.; W]);
        for j in 0..W {
            if (-101.0..=101.).contains(&ix[j]) {
                let (u, v) = points(ix[j] as i32);
                uh[j] = u.head;
                ul[j] = u.tail;
                vh[j] = v.head;
                vl[j] = v.tail;
            }
        }
        let g = |j: usize| {
            (
                Point {
                    head: uh[j],
                    tail: ul[j],
                },
                Point {
                    head: vh[j],
                    tail: vl[j],
                },
            )
        };
        let mut ok = [false; W];
        let mut sine = [0.; W];
        let mut cosine = [0.; W];
        for j in 0..W {
            (sine[j], cosine[j], ok[j]) = estimate::<true>(d[j], de[j], g(j), true, false);
        }
        for j in 0..W {
            let q = qs[j];
            let y = ys[j];
            let index = ix[j];
            let r = Reduced {
                q,
                index,
                y,
                d: d[j],
                de: de[j],
            };
            (s[j], c[j]) = if !r.bounded() || index == 0. {
                sincos(inp[j])
            } else {
                // Near zero the reference rounds after the slope product.
                // Reuse the reduction and anchors, not the grid's delta.
                let (u, v, ok) = if y.abs() < 0.125 {
                    estimate::<true>(d[j], de[j], g(j), false, false)
                } else {
                    (sine[j], cosine[j], ok[j])
                };
                if ok {
                    rotate(inp[j], q as u32, u, v)
                } else {
                    sincos_impl(inp[j], true)
                }
            };
        }
    }
}

#[cold]
#[inline(never)]
fn sincos_impl(angle: f64, fast: bool) -> (f64, f64) {
    let a = angle.abs();
    if !a.is_finite() {
        return (f64::NAN, f64::NAN);
    }
    if a < 1. / 134217728. {
        return (angle, 1.);
    }
    let (quadrant, x) = if a < WIDE_LIMIT {
        let quadrant = (a / std::f64::consts::FRAC_PI_2).round_ties_even() as u32;
        let full = product::<7>(&[quadrant], &HALF_PI);
        (
            quadrant,
            add(fixed(a), negate(full[..6].try_into().unwrap())),
        )
    } else {
        wide_reduction(a)
    };
    let (s, c) = reduced_pair(x, fast);
    rotate(angle, quadrant, s, c)
}

fn rotate(angle: f64, quadrant: u32, s: f64, c: f64) -> (f64, f64) {
    let (s, c) = match quadrant % 4 {
        1 => (c, -s),
        2 => (-s, -c),
        3 => (-c, s),
        _ => (s, c),
    };
    (if angle < 0. { -s } else { s }, c)
}

// Preserve 256 guard bits through reduction at the largest f64 exponent.
fn wide_reduction(a: f64) -> (u32, Fixed) {
    use num_bigint::BigUint;
    use num_traits::ToPrimitive;
    static PI: OnceLock<BigUint> = OnceLock::new();
    let unit = PI.get_or_init(|| {
        BigUint::parse_bytes(
            concat!(
                "1",
                "921fb54442d18469898cc51701b839a252049c1114cf98e804177d4c76273644",
                "a29410f31c6809bbdf2a33679a748636605614dbe4be286e9fc26adadaa3848b",
                "c90b6aecc4bcfd8de89885d34c6fdad617feb96de80d6fdbdc70d7f6b5133f4b",
                "5d3e4822f8963fcc9250cca3d9c8b67b8400f97142c77e0b31b4906c38aba734",
                "d22c7f51fa499ebf06caba47b9475b2c38c5e6ac410aa5773daa520ee12d2cda"
            )
            .as_bytes(),
            16,
        )
        .unwrap()
    });
    let bits = a.to_bits();
    let exponent = (bits >> 52) as usize;
    let mantissa = (bits & ((1u64 << 52) - 1)) | (1u64 << 52);
    let half = unit >> 1usize;
    let scaled = (BigUint::from(mantissa) << (exponent + 1280 - 1023 - 52)) + &half;
    let q = ((&scaled / unit) & BigUint::from(3u32)).to_u32().unwrap();
    let offset = scaled % unit;
    let neg = offset < half;
    let magnitude = if neg {
        (&half - offset) + ((BigUint::from(1u32) << 1120usize) - 1u32)
    } else {
        offset - half
    };
    let mut x = [0; 6];
    for (slot, d) in x.iter_mut().zip((magnitude >> 1120usize).iter_u32_digits()) {
        *slot = d;
    }
    (q, if neg { negate(x) } else { x })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_rounding_matches_strict_series_at_anchors_and_adjacent_floats() {
        const PI_2: f64 = std::f64::consts::FRAC_PI_2;
        let check = |xs: [f64; 8]| {
            let mut s = [f64::INFINITY; 8];
            let mut c = s;
            sincos_into(&xs, &mut s, &mut c);
            for (j, a) in xs.into_iter().enumerate() {
                let (u, v) = sincos_impl(a, false);
                assert_eq!(
                    [s[j].to_bits(), c[j].to_bits()],
                    [u.to_bits(), v.to_bits()],
                    "angle {a:?}"
                );
            }
        };
        for q in [0., 1., 2., 3., 71., 65535., 65536.] {
            for k in -201..=201 {
                let a = q * PI_2 + f64::from(k) / 256.;
                let b = (q + 0.5) * PI_2;
                check([
                    a.next_down(),
                    a,
                    a.next_up(),
                    -a,
                    b.next_down(),
                    b,
                    b.next_up(),
                    -b,
                ]);
            }
        }
        for x in [
            0.,
            f64::from_bits(1),
            f64::MIN_POSITIVE,
            1. / 134217728.,
            0.125,
            WIDE_LIMIT,
            f64::MAX,
            f64::INFINITY,
            f64::NAN,
        ] {
            check([
                x,
                -x,
                x.next_up(),
                -x.next_up(),
                x.next_down(),
                -x.next_down(),
                0.83,
                -0.,
            ]);
        }
        let mut seed = 0xd7c5719d3174bc83u64;
        for _ in 0..4096 {
            check(std::array::from_fn(|i| {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                let x = seed as i64 as f64;
                match i {
                    0 => f64::from_bits(seed),
                    1 => x * 1e-20,
                    2 => x * 1e-14,
                    _ => x * 1e-16,
                }
            }));
        }
    }

    #[test]
    fn columns_preserve_each_lane_at_grid_and_wide_boundaries() {
        let mut seed = 3481u64;
        for page in 0..512 {
            let xs = std::array::from_fn::<_, 64, _>(|i| {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                let q = [0., 1., 63., 1024., 65535., 65536.][page % 6];
                let angle = q * std::f64::consts::FRAC_PI_2 + (page as f64 - 256.) / 256.;
                match i {
                    0 => -0.,
                    1 => 0.,
                    2 => f64::NAN,
                    3 => f64::NEG_INFINITY,
                    4 => f64::MAX,
                    5 => angle,
                    6 => angle.next_down(),
                    7 => angle.next_up(),
                    8..=12 => f64::from_bits(seed),
                    _ => (seed as i64 as f64) / (1u64 << 48) as f64,
                }
            });
            let (s, c) = sincos_columns(&xs);
            for (i, &x) in xs.iter().enumerate() {
                let (u, v) = sincos_impl(x, false);
                assert_eq!(
                    (s[i].to_bits(), c[i].to_bits()),
                    (u.to_bits(), v.to_bits()),
                    "input {x:?}"
                );
            }
        }
    }
    #[test]
    fn rounded_rotations_match_fixed_point_at_boundaries_and_across_exponents() {
        let check = |x: f64| {
            let (s, c) = sincos(x);
            let (u, v) = sincos_impl(x, false);
            assert_eq!(
                [s.to_bits(), c.to_bits()],
                [u.to_bits(), v.to_bits()],
                "angle {x:?}"
            );
        };
        for j in -202..=202 {
            let x = f64::from(j) / 256.;
            for y in [x.next_down(), x, x.next_up()] {
                check(y);
            }
        }
        // Probe exact anchors, midpoints and adjacent floats throughout
        // the bounded reduction and both sides of the fallback threshold.
        for q in [0, 1, 63, 1024, 32768, 65535, 65536] {
            for j in -201..=201 {
                let x = f64::from(q) * std::f64::consts::FRAC_PI_2 + f64::from(j) / 256.;
                for y in [x.next_down(), x, x.next_up()] {
                    check(y);
                }
            }
        }
        for i in 0..4096 {
            let x = f64::from(i) * 0.037 - 64.;
            check(x);
            check(x * WIDE_LIMIT);
        }
        for x in [
            0.,
            -0.,
            f64::MIN_POSITIVE,
            std::f64::consts::PI,
            WIDE_LIMIT,
            f64::MAX,
        ] {
            check(x);
        }
    }
}

pub fn deterministic_math(name: &str) -> bool {
    matches!(
        name,
        "abs"
            | "max"
            | "min"
            | "floor"
            | "ceil"
            | "round"
            | "trunc"
            | "sqrt"
            | "pow"
            | "sin"
            | "cos"
            | "tan"
            | "asin"
            | "acos"
            | "atan"
            | "atan2"
            | "hypot"
            | "log"
            | "exp"
            | "imul"
            | "sign"
            | "cbrt"
            | "log2"
            | "log10"
            | "sinh"
            | "cosh"
            | "tanh"
    )
}
