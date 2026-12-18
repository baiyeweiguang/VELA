//! Exact signs for short sums of products of two or three finite binary64s.
//! Scaling each operand by 2^1074 gives an integer of at most 2098 bits.
//! A 53-bit mantissa occupies four base-2^14 limbs. At most twelve partial
//! products of three such mantissas share a digit. Six signed determinant
//! terms still fit in i64 with the extra 13 shift bits.

const fn digits(n: usize) -> usize {
    (2098 * n).div_ceil(14) + 1
}

pub(crate) struct ExactSum<const N: usize> {
    digits: [i64; digits(3)],
}

impl<const N: usize> Default for ExactSum<N> {
    fn default() -> Self {
        Self {
            digits: [0; digits(3)],
        }
    }
}

fn split(x: f64) -> (u64, usize) {
    const HIDDEN: u64 = 1 << 52;
    let bits = x.abs().to_bits();
    let exponent = (bits >> 52) as usize;
    let mantissa = bits & (HIDDEN - 1);
    if exponent == 0 {
        (mantissa, 0)
    } else {
        (mantissa | HIDDEN, exponent - 1)
    }
}

fn limb(mantissa: u64, index: usize) -> i64 {
    ((mantissa >> (14 * index)) & 0x3fff) as i64
}

impl ExactSum<2> {
    pub fn add_product(&mut self, x: f64, y: f64, coefficient: i32) {
        if x == 0.0 || y == 0.0 {
            return;
        }
        let (a, ax) = split(x);
        let (b, bx) = split(y);
        let shift = ax + bx;
        let sign = if x.is_sign_negative() ^ y.is_sign_negative() {
            -1
        } else {
            1
        };
        let scale = (sign * i64::from(coefficient)) << (shift % 14);
        for i in 0..4 {
            for j in 0..4 {
                self.digits[shift / 14 + i + j] += scale * limb(a, i) * limb(b, j);
            }
        }
    }
}

impl ExactSum<3> {
    pub fn add_product(&mut self, x: f64, y: f64, z: f64, coefficient: i32) {
        if x == 0.0 || y == 0.0 || z == 0.0 {
            return;
        }
        let (a, ax) = split(x);
        let (b, bx) = split(y);
        let (c, cx) = split(z);
        let shift = ax + bx + cx;
        let sign = if x.is_sign_negative() ^ y.is_sign_negative() ^ z.is_sign_negative() {
            -1
        } else {
            1
        };
        let scale = (sign * i64::from(coefficient)) << (shift % 14);
        for i in 0..4 {
            for j in 0..4 {
                for k in 0..4 {
                    self.digits[shift / 14 + i + j + k] +=
                        scale * limb(a, i) * limb(b, j) * limb(c, k);
                }
            }
        }
    }
}

impl<const N: usize> ExactSum<N> {
    pub fn sign(&self) -> i32 {
        let mut carry = 0;
        let mut nonzero = false;
        for &d in &self.digits[..digits(N)] {
            carry += d;
            nonzero |= carry & 0x3fff != 0;
            carry >>= 14;
        }
        if carry < 0 {
            -1
        } else {
            i32::from(nonzero)
        }
    }
}
