//! Structural PCM source. Both library adapters and ordinary VELA objects
//! use read(start, count) in source frames. Never consult filenames here.
use super::{
    graph::sample_error,
    schedule::{Output, Sampling},
    wave::{integer, type_error},
};
use crate::{
    binding::{self, Host},
    clock::seconds,
    value::{Types, Value},
    Error, Result, TypedArray,
};
use num_rational::BigRational;
use std::{ops::Range, rc::Rc};

type V<H> = Value<<H as Host>::T>;
pub(super) fn index<T: Types>(v: &Value<T>, at: usize) -> Result<usize> {
    integer(v)
        .and_then(|n| n.try_into().ok())
        .ok_or_else(|| sample_error(at, "Expected a nonnegative integer sample frame"))
}

pub(super) fn floats<T: Types>(values: impl Iterator<Item = f64>, at: usize) -> Result<Value<T>> {
    let mut data = Vec::with_capacity(values.size_hint().0.saturating_mul(4));
    for n in values {
        let n = n as f32;
        if !n.is_finite() {
            return Err(sample_error(at, "Expected finite Float32 PCM"));
        }
        data.extend_from_slice(&n.to_ne_bytes());
    }
    Ok(Value::Typed(Rc::new(TypedArray {
        kind: 'f',
        data: data.into(),
    })))
}

/// VELA arrays store language numbers. Round each element exactly once when
/// the author explicitly requests a Float32 buffer, as for a JS typed array.
pub(super) fn pack<H: Sampling>(vm: &mut H, args: &[V<H>], at: usize) -> Result<V<H>> {
    let [Value::Array(a)] = args else {
        return Err(type_error(at, "float32 expects one array of numbers"));
    };
    let items = a.borrow();
    vm.budget()
        .charge(at, items.len(), items.len().saturating_mul(4))?;
    floats(items.iter().map(|x| x.as_num().unwrap_or(f64::NAN)), at)
}

/// A finite sample table (also the result of read(path)) supplies the
/// same public method as a user-defined PCM source.
pub(crate) fn table<H: Sampling>(
    vm: &mut H,
    receiver: V<H>,
    args: &[V<H>],
    at: usize,
) -> Result<V<H>> {
    let (Value::Wave(w), [start, count]) = (receiver, args) else {
        return Err(type_error(at, "Expected source.read(start, count)"));
    };
    let data = w
        .data
        .as_ref()
        .filter(|_| w.op == "sample")
        .ok_or_else(|| type_error(at, "Expected sample data"))?;
    let (start, count) = (index(start, at)?, index(count, at)?);
    if start > data.frames() || count > data.frames() - start {
        return Err(sample_error(at, "Read outside PCM source"));
    }
    let len = count * w.channels;
    vm.budget().charge(at, len, len.saturating_mul(4))?;
    floats(
        (0..len).map(|i| data.get(start + i / w.channels)[i % w.channels]),
        at,
    )
}

pub(super) struct Source<T: Types> {
    pub read: Value<T>,
    rate: usize,
    frames: usize,
    channels: usize,
    at: usize,
}

impl<T: Types> Source<T> {
    pub fn bind(input: &Value<T>, at: usize) -> Result<Self> {
        let field = |name: &str| {
            match input {
                Value::Object(o) => o.borrow().get(name).cloned(),
                _ => binding::property(input, name),
            }
            .unwrap_or_default()
        };
        let read = field("read");
        let invalid = || {
            Error::new(at,"E_AUDIO_SOURCE","sound expects {sampleRate, channels, frames, read(start,count)} with finite interleaved Float32 PCM")
        };
        let get = |k| index(&field(k), at).map_err(|_| invalid());
        let (rate, channels, frames) = (get("sampleRate")?, get("channels")?, get("frames")?);
        if !(1..=u32::MAX as usize).contains(&rate)
            || !(1..=2).contains(&channels)
            || frames == 0
            || !read.callable()
        {
            return Err(invalid());
        }
        Ok(Self {
            read,
            rate,
            frames,
            channels,
            at,
        })
    }
    pub fn duration(&self, offset: f64, start: usize, rate: usize) -> Result<usize> {
        let end = super::frame_at(
            seconds(offset) + BigRational::new(self.frames.into(), self.rate.into()),
            rate,
        );
        if end <= start || end == usize::MAX {
            return Err(Error::new(
                self.at,
                "E_AUDIO_TIME",
                "PCM duration outside the sample clock",
            ));
        }
        Ok(end - start)
    }
    // Map the requested slice by absolute integer indices. Include the
    // following frame only when interpolation needs it. Adjacent windows
    // therefore interpolate the same two values as the uninterrupted track.
    pub fn render<H: Sampling<T = T>>(
        &self,
        vm: &mut H,
        input: &Value<T>,
        range: Range<usize>,
    ) -> Result<Output> {
        let rate = vm.options().sample_rate as u128;
        let point = |i: usize| {
            let n = i as u128 * self.rate as u128;
            ((n / rate) as usize, (n % rate) as usize)
        };
        let start = point(range.start).0.min(self.frames);
        let (last, r) = point(range.end - 1);
        let count = (last + 1 + usize::from(r != 0)).min(self.frames) - start;
        let len = count
            .checked_mul(self.channels)
            .ok_or_else(|| sample_error(self.at, "PCM length overflow"))?;
        if count > vm.budget().limits.audio_frames {
            return Err(vm.budget().exceeded(self.at, "audio_frames", count));
        }
        let block = vm.call_method(
            self.read.clone(),
            input.clone(),
            vec![Value::Num(start as f64), Value::Num(count as f64)],
            self.at,
        )?;
        // Validation and resampling begin only after the reader succeeds.
        vm.budget().charge(self.at, len, 0)?;
        let bad = || {
            sample_error(
                self.at,
                "read(start,count) must return exactly count * channels finite Float32 values",
            )
        };
        let Value::Typed(a) = block else {
            return Err(bad());
        };
        if a.kind != 'f' || Some(a.data.len()) != len.checked_mul(4) {
            return Err(bad());
        }
        for data in a.data.chunks(4 * 1024) {
            vm.budget().charge(self.at, 0, 0)?;
            if data
                .chunks_exact(4)
                .any(|b| !f32::from_ne_bytes(b.try_into().unwrap()).is_finite())
            {
                return Err(bad());
            }
        }
        let mut pcm = Vec::with_capacity(range.len() * self.channels);
        if self.rate == rate as usize && count == range.len() {
            // The reader already returned the exact interleaved window.
            // Retain the original cancellation points in local frame units.
            let mut first = range.start;
            while first < range.end {
                if first % 1024 == 0 {
                    vm.budget().charge(self.at, 0, 0)?;
                }
                let n = (1024 - first % 1024).min(range.end - first);
                let offset = (first - start) * self.channels * 4;
                let bytes = &a.data[offset..offset + n * self.channels * 4];
                pcm.extend(
                    bytes
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .copied()
                        .map(f32::from_ne_bytes),
                );
                first += n;
            }
            return Ok((self.channels, pcm));
        }
        for i in range {
            if i % 1024 == 0 {
                vm.budget().charge(self.at, 0, 0)?;
            }
            let (j, r) = point(i);
            for c in 0..self.channels {
                let k = (j - start) * self.channels + c;
                let x = a.get(k).unwrap_or(0.);
                let y = if r == 0 {
                    x
                } else {
                    let u = r as f64 / rate as f64;
                    x * (1. - u) + a.get(k + self.channels).unwrap_or(0.) * u
                };
                pcm.push(y as f32);
            }
        }
        Ok((self.channels, pcm))
    }
}
