//! Waveform declarations. Host handles stay opaque and are never evaluated here.
use super::{reuse, signature, valid, Samples};
use crate::host::Resources;
use crate::{Error, Result, TypedArray};
use sha2::{Digest, Sha256};
use std::{
    cell::{Ref, RefCell},
    rc::Rc,
};

/// Only borrow the kind needed to validate a waveform or link a child node.
pub enum Input<'a, V> {
    Undefined,
    Num(f64),
    Array(&'a RefCell<Vec<V>>),
    Typed(&'a Rc<TypedArray>),
    Wave(&'a Rc<Wave<V>>),
    Callback,
    Other,
}
pub trait Value: Clone + Default {
    fn input(&self) -> Input<'_, Self>;
    fn number(x: f64) -> Self;
    fn as_num(&self) -> Option<f64> {
        if let Input::Num(x) = self.input() {
            Some(x)
        } else {
            None
        }
    }
    fn as_array(&self) -> Option<Ref<'_, Vec<Self>>> {
        if let Input::Array(a) = self.input() {
            Some(a.borrow())
        } else {
            None
        }
    }
}

#[derive(Debug, Default)]
pub struct Wave<V> {
    pub name: String,
    pub(super) op: &'static str,
    pub args: Vec<V>,
    pub sequential: bool,
    pub data: Option<Samples>,
    pub channels: usize,
    #[cfg(feature = "mdct")]
    pub spectrum: Option<super::spectrum::Spectrum>,
    pub id: usize,
    fingerprint: std::cell::OnceCell<String>,
    pub(super) recipe: std::cell::OnceCell<Option<reuse::Key>>,
}

pub(super) fn type_error(at: usize, message: impl Into<String>) -> Error {
    Error::new(at, "E_TYPE", message)
}
pub fn finite(v: &impl Value) -> Option<f64> {
    v.as_num().filter(|x| x.is_finite())
}
pub fn integer(v: &impl Value) -> Option<u64> {
    finite(v)
        .filter(|&x| (0.0..9007199254740992.).contains(&x) && x.trunc() == x)
        .map(|x| x as u64)
}

fn table<V: Value>(
    vm: &mut impl Resources,
    op: &str,
    args: &[V],
    at: usize,
) -> Result<(Samples, usize)> {
    if let ("sample", Input::Typed(data)) = (op, args[0].input()) {
        if !matches!(data.kind, 'f' | 'd') || data.is_empty() {
            return Err(type_error(
                at,
                "sample expects a nonempty Float32Array or Float64Array",
            ));
        }
        let channels = match args.get(2).map(Value::input) {
            None | Some(Input::Undefined) | Some(Input::Num(1.)) => 1,
            Some(Input::Num(2.)) => 2,
            _ => return Err(type_error(at, "sample channels must be 1 or 2")),
        };
        if data.len() % channels != 0 {
            return Err(type_error(
                at,
                "Stereo sample data must contain interleaved left and right pairs",
            ));
        }
        return Ok((Samples::Packed(data.clone(), channels), channels));
    }
    let invalid = || type_error(at, format!("{op} expects a nonempty array"));
    let data = args[0].as_array().ok_or_else(invalid)?;
    let first = data.first().ok_or_else(invalid)?;
    let pairs = op == "envelope" || matches!(first.input(), Input::Array(_));
    vm.budget()
        .charge(at, data.len(), data.len() * if pairs { 96 } else { 16 })?;
    let mut out: Vec<[f64; 2]> = Vec::with_capacity(data.len());
    for item in data.iter() {
        if !pairs {
            let v = finite(item).ok_or_else(|| {
                type_error(
                    at,
                    "sample requires finite samples with a consistent mono or stereo layout",
                )
            })?;
            out.push([v, v]);
        } else {
            let invalid = || {
                type_error(
                    at,
                    format!("Each {op} entry must contain two finite numbers"),
                )
            };
            let row = item.as_array().ok_or_else(invalid)?;
            let [x, y] = row.as_slice() else {
                return Err(invalid());
            };
            let (x, y) = finite(x).zip(finite(y)).ok_or_else(invalid)?;
            if op == "envelope" && (x < 0. || out.last().is_some_and(|prev| x <= prev[0])) {
                return Err(type_error(
                    at,
                    "Envelope times must be nonnegative and strictly increasing",
                ));
            }
            out.push([x, y]);
        }
    }
    Ok((
        Samples::Table(Rc::new(out)),
        if pairs && op == "sample" { 2 } else { 1 },
    ))
}

pub fn construct<V: Value>(
    vm: &mut impl Resources,
    op: &'static str,
    mut args: Vec<V>,
    at: usize,
    id: usize,
) -> Result<Wave<V>> {
    if op == "mdct" {
        // Keep the same export identity for portable modules and linked programs.
        #[cfg(not(feature = "mdct"))]
        return Err(Error::new(
            at,
            "E_UNSUPPORTED",
            "mdct requires a build with the mdct feature",
        ));
        #[cfg(feature = "mdct")]
        {
            let [data] = args.as_slice() else {
                return Err(type_error(at, "mdct expects one spectral data set"));
            };
            return Ok(Wave {
                name: format!("mdct[{id}]"),
                op,
                channels: 1,
                spectrum: Some(super::spectrum::prepare(vm, data, at)?),
                id,
                ..Wave::default()
            });
        }
    }
    let (kinds, defaults) = signature(op);
    let n = if op == "mix" {
        args.len().max(1)
    } else {
        kinds.len()
    };
    let required = n - defaults.len();
    let packed = op == "sample" && matches!(args.first().map(Value::input), Some(Input::Typed(_)));
    let maximum = if packed { 3 } else { n };
    if args.len() < required || args.len() > maximum {
        return Err(type_error(
            at,
            format!("Incorrect number of arguments to {op}"),
        ));
    }
    vm.budget().charge(at, maximum, 256 + 16 * maximum)?;
    let rate = vm.options().sample_rate as f64;
    let mut data = None;
    let mut channels = 1;
    let mut sequential = matches!(
        op,
        "lowpass" | "highpass" | "bandpass" | "notch" | "pink" | "delay" | "reverb"
    );
    args.resize(n.max(args.len()), V::default());
    for i in 0..n {
        let kind = kinds[i % kinds.len()];
        if kind == "table" {
            let result = table(vm, op, &args, at)?;
            data = Some(result.0);
            channels = result.1;
            continue;
        }
        if i >= required && matches!(args[i].input(), Input::Undefined) {
            args[i] = V::number(if kind == "rate" {
                rate
            } else {
                defaults[i - required]
            });
        }
        let v = &args[i];
        if let Input::Wave(w) = v.input() {
            sequential |= w.sequential;
        }
        let callable = matches!(v.input(), Input::Wave(_) | Input::Callback);
        if matches!(kind, "wave" | "mono") {
            if !callable {
                return Err(type_error(
                    at,
                    "Expected a compile-time function as the callback",
                ));
            }
        } else if matches!(
            kind,
            "freq" | "duty" | "value" | "position" | "cutoff" | "q"
        ) && callable
        {
            sequential |= kind == "freq";
        } else if !finite(v).is_some_and(|x| valid(kind, x, rate)) {
            return Err(type_error(
                at,
                format!("Invalid argument {} ({kind}) to {op}", i + 1),
            ));
        }
    }
    args.truncate(n);
    if data.is_some() {
        args.remove(0);
    }
    Ok(Wave {
        name: format!("audio[{id}]"),
        op,
        args,
        sequential,
        data,
        channels,
        id,
        ..Wave::default()
    })
}

impl<V: Value> Wave<V> {
    /// Only graph sources can participate in the scheduled graph and recipe cache.
    pub fn is_graph(&self) -> bool {
        self.op != "mdct"
    }

    /// The host owns graph state, but need not know which sources supply their own reader.
    pub fn read<H: Resources>(
        self: &Rc<Self>,
        vm: &mut H,
        args: Vec<V>,
        at: usize,
        graph: impl FnOnce(&mut H, &Rc<Self>, Vec<V>, usize) -> Result<V>,
    ) -> Result<V> {
        #[cfg(feature = "mdct")]
        if let Some(spectrum) = &self.spectrum {
            let s = args.first().and_then(finite).ok_or_else(|| {
                type_error(
                    at,
                    "mdct The waveform expects a finite local time in seconds",
                )
            })?;
            return spectrum.sample(vm, s).map(V::number);
        }
        graph(vm, self, args, at)
    }

    /// Only immutable declarations are cache keys. Reading a filter never
    /// serializes its delay lines or the mutable state of a previous event.
    pub fn cache_inputs(&self) -> Option<(String, Vec<V>)> {
        if !self.is_graph() {
            return None;
        }
        Some((self.fingerprint().clone(), self.args.clone()))
    }

    pub fn fingerprint(&self) -> &String {
        self.fingerprint.get_or_init(|| {
            let mut key = Sha256::new();
            key.update(self.op.as_bytes());
            key.update([0, self.channels as u8]);
            match &self.data {
                Some(Samples::Table(rows)) => {
                    key.update([1]);
                    for row in rows.iter() {
                        for x in row {
                            key.update(x.to_le_bytes());
                        }
                    }
                }
                Some(Samples::Packed(data, channels)) => {
                    key.update([2, data.kind as u8, *channels as u8]);
                    key.update(&data.data);
                }
                None => {}
            }
            format!("{:x}", key.finalize())
        })
    }
}

impl<V: Value> Wave<V> {
    pub fn sample_property(&self, key: &str) -> Option<f64> {
        if self.op != "sample" {
            return None;
        }
        let frames = self.data.as_ref()?.frames() as f64;
        let rate = self.args[0].as_num()?;
        match key {
            "frames" => Some(frames),
            "channels" => Some(self.channels as f64),
            "duration" => Some(frames / rate),
            "sampleRate" => Some(rate),
            _ => None,
        }
    }
}
