//! Sparse or FFT-backed inverse MDCT with a shared factorization per stream.
use crate::math::sincos;
use rustfft::{num_complex::Complex64, Fft, FftPlanner};
use std::{collections::BTreeMap, f64::consts::PI, sync::Arc};
pub type Bins = BTreeMap<usize, f64>;
fn phasor(angle: f64) -> Complex64 {
    let (sin, cos) = sincos(angle);
    Complex64::new(cos, sin)
}

/// Positive-sign unnormalized DFT with the MDCT half-bin and half-window
/// rotations factored into tables shared by all nonempty frames.
pub struct Transform {
    cost: usize,
    factors: usize,
    roots: Vec<Complex64>,
    pre: Vec<Complex64>,
    post: Vec<Complex64>,
    fft: Option<Arc<dyn Fft<f64>>>,
}

impl Transform {
    pub fn new(hop: usize) -> Self {
        let n = hop * 2;
        let mut cost = 0;
        let mut factors = 0;
        let mut left = n;
        let mut k = 2;
        while k * k <= left {
            if left.is_multiple_of(k) {
                cost += if k == 2 { 1 } else { k };
                left /= k;
                factors += 1;
            } else {
                k += 1;
            }
        }
        if left > 1 {
            cost += if left == 2 { 1 } else { left };
            factors += 1;
        }
        let unit = PI / n as f64;
        let roots = (0..n).map(|j| phasor(2. * unit * j as f64)).collect();
        let pre = (0..hop)
            .map(|k| phasor(unit * (((hop + 1) * k) % (2 * n)) as f64))
            .collect();
        let post = (0..n)
            .map(|r| {
                phasor(unit * (r as f64 + 0.5 + hop as f64 / 2.))
                    * sincos(unit * (r as f64 + 0.5)).0
            })
            .collect();
        Self {
            cost,
            factors,
            roots,
            pre,
            post,
            fft: None,
        }
    }

    pub fn hop(&self) -> usize {
        self.pre.len()
    }
    pub fn cost(&self, count: usize) -> (usize, usize) {
        let n = self.roots.len();
        let sparse = count < self.cost;
        let bytes = if sparse {
            48 + 32 * count
        } else {
            80 + 32 * self.factors
        };
        (
            n.saturating_mul(1 + count.min(self.cost)),
            n.saturating_mul(bytes),
        )
    }
    pub fn decode(&mut self, bins: Bins) -> Vec<f64> {
        let n = self.roots.len();
        let mut frame = vec![Complex64::default(); n];
        if bins.len() < self.cost {
            for (k, value) in bins {
                let z = self.pre[k] * value;
                for (r, x) in frame.iter_mut().enumerate() {
                    *x += z * self.roots[k * r % n];
                }
            }
        } else {
            for (k, value) in bins {
                frame[k] = self.pre[k] * value;
            }
            self.fft
                .get_or_insert_with(|| FftPlanner::new().plan_fft_inverse(n))
                .process(&mut frame);
        }
        frame
            .into_iter()
            .zip(&self.post)
            .map(|(v, p)| (v * p).re)
            .collect()
    }
}
