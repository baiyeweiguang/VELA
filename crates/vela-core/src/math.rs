//! Reproducible binary64 math shared by the VM, audio graph and 3D engine.

use std::sync::OnceLock;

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

/// Fixed-size range reduction for the audio and geometry kernels.

pub fn sincos(angle: f64) -> (f64, f64) {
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
    let mag = if negative(&x) { negate(x) } else { x };
    let (s, c) = if mag[4] < 1 << 29 {
        let (s, c) = series(x);
        (number(s, 160), number(c, 160))
    } else {
        static GRID: OnceLock<[(Fixed, Fixed); 203]> = OnceLock::new();
        let grid =
            GRID.get_or_init(|| std::array::from_fn(|i| series(fixed((i as f64 - 101.) / 128.))));
        let index = number(x, 153).round_ties_even() as i32;
        let (u, v) = grid[(index + 101) as usize];
        let (sd, cd) = series(add(x, negate(fixed(f64::from(index) / 128.))));
        let delta = fixed(number(sd, 160));
        let versine = number(add(ONE, negate(cd)), 160);
        (
            combine(u, v, delta, versine),
            combine(v, negate(u), delta, versine),
        )
    };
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
