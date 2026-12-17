//! Bit-level checks for rotations that change visibility at shared edges.
use super::*;
use crate::math::sincos;
use sha2::{Digest, Sha256};
use std::f64::consts::{PI, TAU};

#[test]
fn orbit_wrap_and_wide_radian_reduction() {
    for (degrees, s, c) in [
        (351., 0xbfc4060b67a8537e, 0x3fef9b24942fe45b),
        (242.5, 0xbfec62648af6576f, 0xbfdd8d4a0e345740),
        (7.5, 0x3fc0b5150f6da2d0, 0x3fefb9ea92ec689b),
    ] {
        let pair = (f64::from_bits(s), f64::from_bits(c));
        assert_eq!(pose::rotation(degrees), pair);
        assert_eq!(pose::rotation(degrees - 360.), pair);
    }
    assert_eq!(pose::rotation(360.), (0., 1.));
    for (x, s, c) in [
        (PI, 0x3ca1a62633145c07, 0xbff0000000000000),
        (TAU, 0xbcb1a62633145c07, 0x3ff0000000000000),
        (16777216., 0xbfe8f22f8433d6ee, 0x3fe40ad67f3f0c9a),
        (1e100, 0xbfd85c5e5b929359, 0x3fed9757496841f5),
        (f64::MAX, 0x3f7452fc98b34e97, 0xbfefffe62ecfab75),
    ] {
        let pair = (f64::from_bits(s), f64::from_bits(c));
        assert_eq!(sincos(x), pair);
        assert_eq!(sincos(-x), (-pair.0, pair.1));
    }
    for x in [0., -0., f64::from_bits(1), -f64::from_bits(1)] {
        let (s, c) = sincos(x);
        assert_eq!(s.to_bits(), x.to_bits());
        assert_eq!(c, 1.);
    }
    for x in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
        let (s, c) = sincos(x);
        assert!(s.is_nan() && c.is_nan());
    }
}

// Digests from the 0.6 integer reference, including signed zero. Hashing
// little-endian doubles keeps thousands of regression vectors compact.
fn pair_digest(xs: impl IntoIterator<Item = f64>) -> String {
    let mut hash = Sha256::new();
    for x in xs {
        for a in [x, -x] {
            let (s, c) = sincos(a);
            hash.update(s.to_le_bytes());
            hash.update(c.to_le_bytes());
        }
    }
    format!("{:x}", hash.finalize())
}

#[test]
fn both_sides_of_quadrant_and_grid_boundaries() {
    let limit: f64 = 16777216.;
    let mut angles = vec![
        0.,
        f64::from_bits(1),
        2f64.powi(-27),
        0.125,
        f64::from_bits(limit.to_bits() - 1),
    ];
    angles.extend((1..10).map(|k| k as f64 * PI / 4.));
    angles.extend((32..203).map(|k| k as f64 / 256.));
    let points = angles
        .into_iter()
        .flat_map(|a| {
            let bits = a.to_bits();
            [
                f64::from_bits(bits.saturating_sub(1)),
                a,
                f64::from_bits(bits + 1),
            ]
        })
        .filter(|&x| x < limit);
    assert_eq!(
        pair_digest(points),
        "834cfc9965e54feed11502132b639da7ed12e2f4482e28ddc7da29bb9c10c47e"
    );
}

#[test]
fn signed_samples_across_fifty_two_exponents() {
    let mut state = 431u64;
    let points = (0..1024).map(|_| {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        let exponent = (state >> 52) % 52 + 996;
        f64::from_bits(exponent << 52 | (state & ((1 << 52) - 1)))
    });
    assert_eq!(
        pair_digest(points),
        "283ca5f7df845f5fbcc015bc75c4f1d36ce417249a32dccf6ca7035a2772d9f6"
    );
}

#[test]
fn decimal_rounding_handles_halfway_values_and_neighbors() {
    assert_eq!(paths::round_decimal(2.675, 2), 2.67);
    assert_eq!(paths::round_decimal(1.125, 2), 1.12);
    for digits in 0..=10 {
        let h = 0.5 / 10f64.powi(digits);
        for m in [
            0.,
            0.5,
            1.5,
            2.5,
            1.125,
            2.675,
            0.0000005,
            1e18,
            h,
            f64::from_bits(h.to_bits() - 1),
            f64::from_bits(h.to_bits() + 1),
        ] {
            for x in [m, -m] {
                let expected = format!("{:.*}", digits as usize, x).parse::<f64>().unwrap();
                let value = paths::round_decimal(x, digits);
                assert_eq!(
                    value.to_bits(),
                    expected.to_bits(),
                    "{x} at {digits} digits"
                );
                let text = paths::fmt(x, digits);
                assert_eq!(text.parse::<f64>().unwrap(), expected);
                assert_ne!(text, "-0");
            }
        }
    }
}
