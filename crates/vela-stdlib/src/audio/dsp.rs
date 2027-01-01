//! Stateful operations available only to audio providers.
use crate::{Error, Result as MediaResult};
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{ToPrimitive, Zero};
/// All media cuts and events quantize *absolute boundaries*. Adjacent
/// intervals therefore share a single frame even on half-sample ties.
pub fn frame_at(seconds: BigRational, rate: usize) -> usize {
    (seconds * BigInt::from(rate))
        .round()
        .to_integer()
        .to_usize()
        .unwrap_or(usize::MAX)
}

pub fn window(
    start: BigRational,
    duration: Option<BigRational>,
    rate: usize,
) -> MediaResult<(usize, Option<usize>)> {
    let end = duration.map(|d| &start + d);
    if start < BigRational::zero()
        || end.as_ref().is_some_and(|t| *t <= start)
        || end.as_ref().unwrap_or(&start) * BigInt::from(rate)
            >= BigRational::from_integer(BigInt::from(1u64 << 53))
    {
        return Err(Error::new(0, "E_EXPORT_TIME", "Expected a nonnegative start and positive duration within the exact sample frame range"));
    }
    let first = frame_at(start, rate);
    let last = end.map(|t| frame_at(t, rate));
    Ok((first, last))
}
use crate::TypedArray;
use std::f64::consts::{PI, TAU};
use std::rc::Rc;

use super::signature;

pub fn valid(kind: &str, x: f64, rate: f64) -> bool {
    x.is_finite()
        && match kind {
            "duration" => x > 0.,
            "attack" | "release" => x >= 0.,
            "freq" => x >= 0. && x <= rate / 2.,
            "duty" => x > 0. && x < 1.,
            "position" => (-1.0..=1.).contains(&x),
            "cutoff" => x > 0. && x < rate / 2.,
            "q" => (0.001..=1000.).contains(&x),
            "seed" | "rate" => {
                x.trunc() == x && x >= if kind == "seed" { 0. } else { 1. } && x < 9007199254740992.
            }
            "delay" => x > 0. && x <= 10.,
            "rt60" => x > 0. && x <= 60.,
            "feedback" => x > -1. && x < 1.,
            "mix" => (0.0..=1.).contains(&x),
            "value" | "mono" => true,
            _ => false,
        }
}

pub type Frame = [f64; 2];
pub fn noise(n: u64, seed: u64) -> f64 {
    crate::math::random(seed, n.wrapping_add(1)) * 2. - 1.
}

fn wrap(x: f64) -> f64 {
    x - x.floor()
}

// Polynomial corrections at discontinuities of the wave and its derivative.
fn blep(t: f64, dt: f64) -> f64 {
    if t < dt {
        let x = t / dt - 1.;
        -x * x
    } else if t > 1. - dt {
        let x = (t - 1.) / dt + 1.;
        x * x
    } else {
        0.
    }
}
fn blamp(t: f64, dt: f64) -> f64 {
    if dt == 0. {
        return 0.;
    }
    let x = (1. - t.min(1. - t) / dt).max(0.);
    x * x * x
}

#[derive(Default)]
pub struct Filter {
    freq: f64,
    q: f64,
    k: f64,
    a1: f64,
    a2: f64,
    a3: f64,
    z1: Frame,
    z2: Frame,
}
impl Filter {
    fn tune(&mut self, freq: f64, q: f64, rate: f64) -> Option<()> {
        if !valid("cutoff", freq, rate) || !valid("q", q, rate) {
            return None;
        }
        if (freq, q) != (self.freq, self.q) {
            self.freq = freq;
            self.q = q;
            let g = (PI * freq / rate).tan();
            self.k = 1. / q;
            self.a1 = 1. / (1. + g * (g + self.k));
            self.a2 = g * self.a1;
            self.a3 = g * self.a2;
        }
        Some(())
    }
    fn process(&mut self, x: f64, c: usize, mode: &FilterMode) -> Option<f64> {
        let v3 = x - self.z2[c];
        let v1 = self.a1 * self.z1[c] + self.a2 * v3;
        let v2 = self.z2[c] + self.a2 * self.z1[c] + self.a3 * v3;
        self.z1[c] = 2. * v1 - self.z1[c];
        self.z2[c] = 2. * v2 - self.z2[c];
        if !self.z1[c].is_finite() || !self.z2[c].is_finite() {
            return None;
        }
        let band = self.k * v1;
        Some(match mode {
            FilterMode::Low => v2,
            FilterMode::Band => band,
            FilterMode::High => x - band - v2,
            FilterMode::Notch => x - band,
        })
    }
}

pub struct Delay {
    buffer: Vec<Frame>,
    feedback: f64,
}
impl Delay {
    fn tick(&mut self, n: usize, x: Frame) -> Option<Frame> {
        let i = n % self.buffer.len();
        let wet = self.buffer[i];
        for c in 0..2 {
            let v = x[c] + self.feedback * wet[c];
            if !v.is_finite() {
                return None;
            }
            self.buffer[i][c] = v;
        }
        Some(wet)
    }
}

#[derive(Clone, Debug)]
pub enum Samples {
    Table(Rc<Vec<Frame>>),
    Packed(Rc<TypedArray>, usize),
}

impl Samples {
    pub fn frames(&self) -> usize {
        match self {
            Self::Table(data) => data.len(),
            Self::Packed(data, channels) => data.len() / channels,
        }
    }
    pub(super) fn get(&self, i: usize) -> Frame {
        match self {
            Self::Table(data) => data.get(i).copied().unwrap_or_default(),
            Self::Packed(data, 1) => [data.get(i).unwrap_or(0.); 2],
            Self::Packed(data, _) => {
                let Some(j) = i.checked_mul(2) else {
                    return [0.; 2];
                };
                [data.get(j).unwrap_or(0.), data.get(j + 1).unwrap_or(0.)]
            }
        }
    }
    fn sample(&self, n: usize, s: f64, rate: f64, source_rate: f64) -> Frame {
        if rate == source_rate && s == n as f64 / rate {
            return self.get(n);
        }
        let t = s * source_rate;
        let len = self.frames();
        if !(0.0..len as f64).contains(&t) {
            return [0.; 2];
        }
        let i = t as usize;
        let u = t - i as f64;
        let (a, b) = (self.get(i), self.get(i + 1));
        std::array::from_fn(|c| a[c] * (1. - u) + b[c] * u)
    }
}

pub enum Tone {
    Sine,
    Saw,
    Square,
    Triangle,
}
pub enum FilterMode {
    Low,
    High,
    Band,
    Notch,
}
pub enum Op {
    Tone(Tone, f64),
    White,
    Pink([f64; 12]),
    Sample(Samples),
    Envelope(Rc<Vec<Frame>>, usize),
    Gain,
    Fade,
    Mix,
    Pan,
    Stereo,
    Filter(FilterMode, Filter),
    Delay(Vec<Delay>),
}

pub enum Argument {
    Source(usize),
    Literal(f64),
}
impl Argument {
    fn frame(&self, previous: &[Frame]) -> Frame {
        match *self {
            Self::Source(i) => previous[i],
            Self::Literal(x) => [x; 2],
        }
    }
}

impl Op {
    /// Construct an operator only after the caller has reserved its working set.
    pub fn prepare<E>(
        op: &str,
        args: &[Argument],
        data: Option<&Samples>,
        rate: f64,
        reserve: impl FnOnce(usize) -> Result<(), E>,
    ) -> Result<Self, E> {
        let param = |i: usize| match args[i] {
            Argument::Literal(v) => v,
            _ => unreachable!("validated fixed parameter"),
        };
        let delay = [if op == "delay" { param(1) } else { 0. }];
        let times: &[f64] = match op {
            "delay" => &delay,
            "reverb" => &[0.0297, 0.0371, 0.0411, 0.0437],
            _ => &[],
        };
        let lengths = times.iter().map(|t| ((rate * t + 0.5) as usize).max(1));
        let table = match data {
            Some(Samples::Table(rows)) => rows.len(),
            _ => 0,
        };
        reserve(512 + 16 * (args.len() + table + lengths.clone().sum::<usize>()))?;
        Ok(match op {
            "sine" => Op::Tone(Tone::Sine, 0.),
            "saw" => Op::Tone(Tone::Saw, 0.),
            "triangle" => Op::Tone(Tone::Triangle, 0.),
            "square" => Op::Tone(Tone::Square, 0.),
            "white" => Op::White,
            "pink" => Op::Pink([0.; 12]),
            "sample" => Op::Sample(data.cloned().unwrap()),
            "envelope" => {
                let Some(Samples::Table(points)) = data else {
                    unreachable!()
                };
                Op::Envelope(points.clone(), 0)
            }
            "gain" => Op::Gain,
            "fade" => Op::Fade,
            "mix" => Op::Mix,
            "pan" => Op::Pan,
            "stereo" => Op::Stereo,
            "lowpass" | "highpass" | "bandpass" | "notch" => Op::Filter(
                match op {
                    "lowpass" => FilterMode::Low,
                    "highpass" => FilterMode::High,
                    "bandpass" => FilterMode::Band,
                    _ => FilterMode::Notch,
                },
                Filter::default(),
            ),
            "delay" | "reverb" => Op::Delay(
                lengths
                    .map(|len| Delay {
                        buffer: vec![[0.; 2]; len],
                        feedback: if op == "delay" {
                            param(2)
                        } else {
                            (0.001f64.ln() * len as f64 / (param(1) * rate)).exp()
                        },
                    })
                    .collect(),
            ),
            _ => unreachable!("invalid waveform operator"),
        })
    }
    /// Source slots are checked at sample time, literals at graph construction.
    pub fn inputs(&self, channels: usize) -> (&'static str, &'static [&'static str], usize) {
        match self {
            Self::Tone(..) => ("tone", signature("square").0, 1),
            Self::Filter(..) => ("filter", signature("lowpass").0, 1),
            Self::Gain => ("gain", signature("gain").0, 1),
            Self::Pan => ("pan", signature("pan").0, 2),
            Self::Stereo => ("stereo", signature("stereo").0, 2),
            Self::Sample(_) => ("", &[], channels),
            _ => ("", &[], 1),
        }
    }

    pub fn process(
        &mut self,
        args: &[Argument],
        channels: usize,
        previous: &[Frame],
        s: f64,
        n: usize,
        rate: f64,
    ) -> Option<Frame> {
        let p = |i: usize| args[i].frame(previous)[0];
        let input = || args[0].frame(previous);
        Some(match self {
            Op::Tone(kind, phase) => {
                let freq = p(0);
                if !(0.0..=rate / 2.).contains(&freq) {
                    return None;
                }
                let dt = freq / rate;
                let t = match args[0] {
                    Argument::Source(_) => {
                        let old = *phase;
                        *phase = wrap(*phase + dt);
                        old
                    }
                    Argument::Literal(_) => wrap(s * freq),
                };
                let value = match kind {
                    Tone::Sine => (TAU * t).sin(),
                    Tone::Saw => 2. * t - 1. - blep(t, dt),
                    Tone::Square => {
                        let duty = p(1);
                        if !(0. < duty && duty < 1.) {
                            return None;
                        }
                        let edge = t - duty;
                        (if edge < 0. { 1. } else { -1. }) + blep(t, dt)
                            - blep(if edge < 0. { edge + 1. } else { edge }, dt)
                    }
                    Tone::Triangle => {
                        let edge = if t < 0.5 { t + 0.5 } else { t - 0.5 };
                        1. - 4. * (t - 0.5).abs()
                            + (4. * dt / 3.) * (blamp(t, dt) - blamp(edge, dt))
                    }
                };
                [value; 2]
            }
            Op::White => [noise(n as u64, p(0) as u64); 2],
            Op::Pink(rows) => {
                let seed = p(0) as u64;
                if n == 0 {
                    for (i, x) in rows.iter_mut().enumerate() {
                        *x = noise(i as u64, seed);
                    }
                }
                rows[(n + 1).trailing_zeros() as usize % 12] = noise(12 + 2 * n as u64, seed);
                let sum = rows.iter().fold(0., |a, b| a + b);
                [(sum + noise(13 + 2 * n as u64, seed)) / 13.; 2]
            }
            Op::Sample(source) => source.sample(n, s, rate, p(0)),
            Op::Envelope(data, i) => {
                if data[*i][0] > s {
                    *i = data.partition_point(|x| x[0] <= s).saturating_sub(1);
                }
                while *i + 1 < data.len() && data[*i + 1][0] <= s {
                    *i += 1;
                }
                let [t, y] = data[*i];
                if s <= data[0][0] || *i + 1 == data.len() {
                    [y; 2]
                } else {
                    let [t1, y1] = data[*i + 1];
                    let u = (s - t) / (t1 - t);
                    [y * (1. - u) + y1 * u; 2]
                }
            }
            Op::Gain => input().map(|x| x * p(1)),
            Op::Fade => {
                let (d, a, r) = (p(1), p(2), p(3));
                let gain = if s < 0. || s >= d {
                    0.
                } else {
                    let attack = if a == 0. { 1. } else { s / a };
                    let release = if r == 0. { 1. } else { (d - s) / r };
                    1f64.min(attack).min(release)
                };
                input().map(|x| x * gain)
            }
            Op::Mix => {
                let mut y = [0.; 2];
                for arg in args {
                    let x = arg.frame(previous);
                    y[0] += x[0];
                    y[1] += x[1];
                }
                y
            }
            Op::Stereo => [p(0), p(1)],
            Op::Pan => {
                let pos = p(1);
                if !(-1.0..=1.0).contains(&pos) {
                    return None;
                }
                [
                    p(0) * ((1. - pos) / 2.).sqrt(),
                    p(0) * ((1. + pos) / 2.).sqrt(),
                ]
            }
            Op::Filter(mode, f) => {
                f.tune(p(1), p(2), rate)?;
                let x = input();
                let left = f.process(x[0], 0, mode)?;
                [
                    left,
                    if channels == 1 {
                        left
                    } else {
                        f.process(x[1], 1, mode)?
                    },
                ]
            }
            Op::Delay(lines) => {
                let x = input();
                let mut wet = [0.; 2];
                for line in lines.iter_mut() {
                    let echo = line.tick(n, x)?;
                    wet[0] += echo[0];
                    wet[1] += echo[1];
                }
                let mix = p(args.len() - 1);
                let scale = 1. / lines.len() as f64;
                std::array::from_fn(|c| x[c] * (1. - mix) + wet[c] * scale * mix)
            }
        })
    }
}
