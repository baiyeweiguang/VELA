//! Sparse grouped spectra. Inputs are frozen at construction, the transform
//! runs lazily on first use, and no storage scales with gaps between groups.
use super::{dsp::noise, finite, integer, type_error};
use crate::{math::sincos, Error, Result, Value, Vm};
use num_rational::BigRational;
use num_traits::ToPrimitive;
use rustfft::{num_complex::Complex64, Fft, FftPlanner};
use sha2::{Digest, Sha256};
use std::{
    cell::{Ref, RefCell},
    collections::BTreeMap,
    f64::consts::PI,
    sync::Arc,
};

const SAFE: u64 = 1 << 53;
type Bins = BTreeMap<usize, f64>;
type Rows = BTreeMap<u64, Bins>;
type Pcm = BTreeMap<u64, Vec<f64>>;

fn invalid(at: usize, msg: &str) -> Error {
    type_error(at, format!("mdct {msg}"))
}

fn array<'a>(v: &'a Value, at: usize, msg: &str) -> Result<Ref<'a, Vec<Value>>> {
    match v {
        Value::Array(x) => Ok(x.borrow()),
        _ => Err(invalid(at, msg)),
    }
}

fn gain(db: f64, at: usize) -> Result<f64> {
    if !db.is_finite() {
        return Err(invalid(at, "Total gain in dB must be finite"));
    }
    let x = 10f64.powf(db / 20.);
    if !x.is_finite() {
        return Err(invalid(at, "Gain is out of range"));
    }
    Ok(x)
}

fn frame(vm: &mut Vm, src: &Value, base: f64, hop: usize, quant: f64, at: usize) -> Result<Bins> {
    let msg = "Expected a frame of the form [gainOffsetDb,...runs]";
    let data = array(src, at, msg)?;
    let offset = data
        .first()
        .and_then(finite)
        .ok_or_else(|| invalid(at, msg))?;
    vm.charge(at, data.len(), 96 + 8 * data.len())?;
    let gain = gain(base + offset, at)?;
    let mut bins = Bins::new();
    for run in &data[1..] {
        let msg = "Expected a run of the form [k,...q]";
        let values = array(run, at, msg)?;
        let k = values
            .first()
            .and_then(integer)
            .filter(|_| values.len() >= 2)
            .ok_or_else(|| invalid(at, msg))?;
        if k + values.len() as u64 - 1 > hop as u64 {
            return Err(invalid(at, "Bin run exceeds the frame bounds"));
        }
        vm.charge(at, values.len(), 112 * values.len())?;
        for (i, v) in values[1..].iter().enumerate() {
            let q = finite(v)
                .filter(|x| x.fract() == 0. && x.abs() <= quant)
                .ok_or_else(|| {
                    invalid(
                        at,
                        "Quantized coefficients must be integers in [-quant,quant]",
                    )
                })?;
            let x = q / quant;
            if bins.insert(k as usize + i, gain * x * x.abs()).is_some() {
                return Err(invalid(at, "Bin runs within a frame cannot overlap"));
            }
        }
    }
    Ok(bins)
}

struct Band {
    lo: usize,
    hi: usize,
    points: Vec<(u64, f64)>,
}
fn bands(vm: &mut Vm, values: &[Value], hop: usize, at: usize) -> Result<Vec<Band>> {
    vm.charge(at, values.len(), 96 * values.len())?;
    let mut out = Vec::new();
    for v in values {
        let msg = "Expected a band of the form [lo,hi,...points]";
        let data = array(v, at, msg)?;
        if data.len() < 3 {
            return Err(invalid(at, msg));
        }
        let bounds = || invalid(at, "Band limits must satisfy 0 <= lo < hi <= hop");
        let lo = integer(&data[0]).ok_or_else(bounds)?;
        let hi = integer(&data[1]).ok_or_else(bounds)?;
        if lo >= hi || hi > hop as u64 {
            return Err(bounds());
        }
        vm.charge(at, data.len(), 8 * data.len())?;
        let mut points = Vec::new();
        for p in &data[2..] {
            let msg = "Band control points must have the form [frame,db]";
            let pair = array(p, at, msg)?;
            let [x, y] = pair.as_slice() else {
                return Err(invalid(at, msg));
            };
            let i = integer(x).ok_or_else(|| invalid(at, msg))?;
            let db = finite(y).ok_or_else(|| invalid(at, msg))?;
            if points.last().is_some_and(|&(last, _)| last >= i) {
                return Err(invalid(
                    at,
                    "Band control point frame indices must be strictly increasing",
                ));
            }
            points.push((i, db));
        }
        out.push(Band {
            lo: lo as usize,
            hi: hi as usize,
            points,
        });
    }
    out.sort_by_key(|b| b.lo);
    if out.windows(2).any(|w| w[0].hi > w[1].lo) {
        return Err(invalid(at, "Noise bands within a group cannot overlap"));
    }
    Ok(out)
}

fn frame_error(mut err: Error, m: u64, start: u64) -> Error {
    err.details.insert("mdct_frame".into(), (m - start).into());
    err.details.insert("mdct_absolute_frame".into(), m.into());
    err
}

fn group(vm: &mut Vm, src: &Value, hop: usize, quant: f64, at: usize) -> Result<Rows> {
    let msg = "A group requires [start,gainDb,frames] with an optional fourth array of bands";
    let g = array(src, at, msg)?;
    if !(3..=4).contains(&g.len()) {
        return Err(invalid(at, msg));
    }
    let msg = "Group start must be a nonnegative integer and gain must be finite";
    let start = integer(&g[0]).ok_or_else(|| invalid(at, msg))?;
    let base = finite(&g[1]).ok_or_else(|| invalid(at, msg))?;
    let msg = "frames and bands must be arrays";
    let frames = array(&g[2], at, msg)?;
    let bands = if g.len() == 4 {
        bands(vm, &array(&g[3], at, msg)?, hop, at)?
    } else {
        Vec::new()
    };
    if start + frames.len() as u64 > SAFE {
        return Err(invalid(
            at,
            "Absolute frame index exceeds the safe integer range",
        ));
    }
    // Check all ranges and charge before expanding even the first interval.
    for b in &bands {
        let first = b.points[0].0;
        let last = b.points.last().unwrap().0;
        if start + last > (SAFE - b.hi as u64) / hop as u64 {
            return Err(invalid(
                at,
                "Band noise index exceeds the safe integer range",
            ));
        }
        let count = ((last - first + 1) as usize).saturating_mul(b.hi - b.lo);
        vm.charge(at, count, 192usize.saturating_mul(count))?;
    }
    let mut rows = Rows::new();
    if frames.is_empty() && bands.is_empty() {
        return Ok(rows);
    }
    vm.charge(at, 1, 1024)?;
    for (i, f) in frames.iter().enumerate() {
        let m = start + i as u64;
        let values = frame(vm, f, base, hop, quant, at).map_err(|e| frame_error(e, m, start))?;
        if !values.is_empty() {
            rows.insert(m, values);
        }
    }
    for band in &bands {
        let mut prev = band.points[0];
        for (p, &(end, db)) in band.points.iter().enumerate() {
            let first = prev.0 + u64::from(p != 0);
            for n in first..=end {
                let level = if n == end {
                    db
                } else {
                    let t = (n - prev.0) as f64 / (end - prev.0) as f64;
                    (1. - t) * prev.1 + t * db
                };
                let m = start + n;
                let strength = gain(base + level, at).map_err(|e| frame_error(e, m, start))?;
                let row = rows.entry(m).or_default();
                let empty = (band.lo..band.hi).filter(|k| row.get(k).copied().unwrap_or(0.) == 0.);
                let noise = empty
                    .map(|k| (k, noise(m * hop as u64 + k as u64, 42)))
                    .collect::<Vec<_>>();
                let norm = noise.iter().map(|(_, x)| x * x).sum::<f64>().sqrt();
                if norm != 0. {
                    for (k, x) in noise {
                        row.insert(k, strength * (x / norm));
                    }
                }
            }
            prev = (end, db);
        }
    }
    Ok(rows)
}

#[derive(Debug)]
pub struct Spectrum {
    rate: f64,
    hop: usize,
    end: f64,
    at: usize,
    spectra: RefCell<Option<Rows>>,
    pcm: RefCell<Pcm>,
}

pub fn prepare(vm: &mut Vm, data: &Value, at: usize) -> Result<Spectrum> {
    let msg = "Expected [[rate,hop,quant],...groups]";
    let rows = array(data, at, msg)?;
    let header = rows.first().ok_or_else(|| invalid(at, msg))?;
    let msg = "rate, hop and quant must be positive integers";
    let header = array(header, at, msg)?;
    let [rate, hop, quant] = header.as_slice() else {
        return Err(invalid(at, msg));
    };
    let read = |v: &Value| {
        integer(v)
            .filter(|&x| x > 0)
            .ok_or_else(|| invalid(at, msg))
    };
    let rate = read(rate)? as f64;
    let hop = usize::try_from(read(hop)?).map_err(|_| vm.exceeded(at, "array", usize::MAX))?;
    let quant = read(quant)? as f64;
    vm.capacity(hop.saturating_mul(2), at, 0)?;
    vm.charge(at, rows.len(), 256 + 8 * rows.len())?;
    let mut spectra = Rows::new();
    // Resolve overlapping groups in the spectrum, before any transform.
    // Retain a single binary64 value for ordinary bins. Only colliding bins
    // need exact accumulators to preserve cancellation beyond f64::MAX.
    let mut sums: BTreeMap<(u64, usize), BigRational> = BTreeMap::new();
    for (idx, src) in rows[1..].iter().enumerate() {
        let values = group(vm, src, hop, quant, at).map_err(|mut e| {
            e.details.insert("mdct_group".into(), idx.into());
            e
        })?;
        for (m, bins) in values {
            let Some(existing) = spectra.get_mut(&m) else {
                spectra.insert(m, bins);
                continue;
            };
            if existing.is_empty() {
                *existing = bins;
                continue;
            }
            vm.charge(at, bins.len(), 128 * bins.len())?;
            for (k, value) in bins {
                if let Some(old) = existing.get(&k) {
                    if value != 0. {
                        let entry = sums
                            .entry((m, k))
                            .or_insert_with(|| BigRational::from_float(*old).unwrap());
                        *entry += BigRational::from_float(value).unwrap();
                    }
                } else {
                    existing.insert(k, value);
                }
            }
        }
    }
    for ((m, k), sum) in sums {
        let x = sum.to_f64().filter(|x| x.is_finite()).ok_or_else(|| {
            let mut e = type_error(at, "The sum of mdct spectral coefficients is out of range");
            e.details.insert("mdct_absolute_frame".into(), m.into());
            e.details.insert("mdct_bin".into(), k.into());
            e
        })?;
        spectra.get_mut(&m).unwrap().insert(k, x);
    }
    spectra.retain(|_, row| {
        row.retain(|_, x| *x != 0.);
        !row.is_empty()
    });
    vm.charge(at, 0, 80 * spectra.len())?;
    let end = spectra
        .keys()
        .next_back()
        .map_or(0., |&m| ((m + 1) as u128 * hop as u128) as f64);
    Ok(Spectrum {
        rate,
        hop,
        end,
        at,
        spectra: RefCell::new(Some(spectra)),
        pcm: RefCell::new(Pcm::new()),
    })
}

fn phasor(angle: f64) -> Complex64 {
    let (sin, cos) = sincos(angle);
    Complex64::new(cos, sin)
}

/// Positive-sign unnormalized DFT with the MDCT half-bin and half-window
/// rotations factored into tables shared by all nonempty frames.
struct Transform {
    cost: usize,
    factors: usize,
    roots: Vec<Complex64>,
    pre: Vec<Complex64>,
    post: Vec<Complex64>,
    fft: Option<Arc<dyn Fft<f64>>>,
}

impl Transform {
    fn new(vm: &mut Vm, hop: usize, at: usize) -> Result<Self> {
        let n = hop * 2;
        vm.charge(at, 4 * n, 128 * n)?;
        let mut cost = 0;
        let mut factors = 0;
        let mut left = n;
        let mut k = 2;
        while k * k <= left {
            if left % k == 0 {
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
        Ok(Self {
            cost,
            factors,
            roots,
            pre,
            post,
            fft: None,
        })
    }

    fn add(&mut self, vm: &mut Vm, m: u64, bins: Bins, output: &mut Pcm, at: usize) -> Result<()> {
        let n = self.roots.len();
        let hop = self.pre.len();
        let sparse = bins.len() < self.cost;
        let bytes = if sparse {
            48 + 32 * bins.len()
        } else {
            80 + 32 * self.factors
        };
        vm.charge(
            at,
            n.saturating_mul(1 + bins.len().min(self.cost)),
            n.saturating_mul(bytes),
        )?;
        // The decoded frame is independent of its absolute placement after
        // band synthesis. Replaying it retains the same logical work budget.
        let key = (crate::incremental::enabled(vm)).then(|| {
            let mut key = Sha256::new();
            key.update(n.to_le_bytes());
            for (k, x) in &bins {
                key.update(k.to_le_bytes());
                key.update(x.to_le_bytes());
            }
            key.finalize()
        });
        let bytes = key
            .as_ref()
            .and_then(|key| crate::incremental::product_get(vm, "mdct", key))
            .filter(|data| data.len() == 8 * n);
        let decoded: Vec<f64> = if let Some(bytes) = bytes {
            bytes
                .chunks_exact(8)
                .map(|b| f64::from_le_bytes(b.try_into().unwrap()))
                .collect()
        } else {
            let mut frame = vec![Complex64::default(); n];
            if sparse {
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
            let row = frame
                .into_iter()
                .zip(&self.post)
                .map(|(v, p)| (v * p).re)
                .collect::<Vec<_>>();
            if let Some(key) = key {
                crate::incremental::product_put(
                    vm,
                    "mdct",
                    &key,
                    row.iter().flat_map(|x| x.to_le_bytes()).collect(),
                );
            }
            row
        };
        for block in m.saturating_sub(1)..=m {
            if !output.contains_key(&block) {
                vm.charge(at, hop, 192 + 8 * hop)?;
            }
            let dest = output.entry(block).or_insert_with(|| vec![0.; hop]);
            let start = if block == m { hop } else { 0 };
            for (r, x) in dest.iter_mut().enumerate() {
                *x += decoded[start + r];
            }
        }
        Ok(())
    }
}

impl Spectrum {
    pub fn sample(&self, vm: &mut Vm, s: f64) -> Result<f64> {
        let x = s * self.rate;
        if !(0.0..self.end).contains(&x) {
            return Ok(0.);
        }
        if let Some(rows) = self.spectra.borrow_mut().take() {
            let mut output = self.pcm.borrow_mut();
            let mut transform = None;
            for (m, bins) in rows {
                let annotate = |mut e: Error| {
                    e.details.insert("mdct_absolute_frame".into(), m.into());
                    e
                };
                if transform.is_none() {
                    transform = Some(Transform::new(vm, self.hop, self.at).map_err(annotate)?);
                }
                transform
                    .as_mut()
                    .unwrap()
                    .add(vm, m, bins, &mut output, self.at)
                    .map_err(annotate)?;
            }
        }
        let blocks = self.pcm.borrow();
        let value = |i: u128| {
            let block = (i / self.hop as u128) as u64;
            let offset = (i % self.hop as u128) as usize;
            blocks.get(&block).map_or(0., |v| v[offset])
        };
        let i = x as u128;
        let t = x - i as f64;
        Ok(value(i) * (1. - t) + value(i + 1) * t)
    }
}
