//! Compile-time audio. Waveform handles own immutable recipes, while state
//! (filter history, oscillator phase, delay lines) belongs to a single read.
mod dsp;
mod effects;
mod events;
mod graph;
mod mdct;
mod mix;
mod reuse;
mod wav;

use crate::{Error, Options, Result, Value, Vm};
pub(crate) use dsp::noise;
use dsp::Samples;
use serde::Serialize;
use serde_json::{json, Value as Json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::{Rc, Weak};

pub const EXPORTS: &[&str] = &[
    "sine", "saw", "square", "triangle", "white", "pink", "noise", "fade", "envelope", "gain",
    "mix", "pan", "stereo", "lowpass", "highpass", "bandpass", "notch", "delay", "reverb",
    "sample", "read", "mdct",
];

#[derive(Debug)]
pub struct Wave {
    pub name: String,
    op: &'static str,
    args: Vec<Value>,
    sequential: bool,
    data: Option<Samples>,
    channels: usize,
    spectrum: Option<mdct::Spectrum>,
    id: usize,
    fingerprint: std::cell::OnceCell<String>,
    recipe: std::cell::OnceCell<Option<reuse::Key>>,
}

#[derive(Serialize, Debug)]
pub struct AudioEvent {
    pub index: usize,
    pub at: usize,
    pub file: usize,
    pub track: usize,
    pub start: usize,
    pub frames: usize,
    pub channels: Option<usize>,
    pub calls: Vec<(String, usize)>,
    #[serde(default)]
    pub call_files: Vec<usize>,
    #[serde(skip)]
    pub pcm: Vec<f32>,
}

#[derive(Default)]
pub struct Audio {
    pub events: Vec<AudioEvent>,
    pub pcm: Vec<u8>,
    pub sample_calls: usize,
    pub peak: f64,
    pub peak_position: usize,
    pub clipped_frames: usize,
    pub optimized_events: usize,
    pub cache_hits: usize,
    reuse: reuse::Cache,
    pub(crate) reuse_stats: reuse::Stats,
    repeated: HashMap<[u8; 32], events::Repeated>,
    next_id: usize,
    readers: HashMap<usize, (Weak<Wave>, graph::Reader)>,
    active: HashSet<usize>,
    analysis: effects::Analysis,
}

impl Audio {
    /// Keep committed PCM, events and counters available for diagnostics.
    /// Pending readers may hold large delay lines even if compilation failed.
    pub(crate) fn release_working_set(&mut self) {
        self.readers = HashMap::new();
        self.active = HashSet::new();
        self.repeated = HashMap::new();
        self.reuse = reuse::Cache::default();
        self.analysis = effects::Analysis::default();
    }

    pub fn summary(&self, opts: &Options) -> Json {
        let selected = (!opts.tracks.is_empty()).then_some(&opts.tracks);
        let tracks = self.events.iter().map(|e| e.track).collect::<BTreeSet<_>>();
        let hash = (!self.pcm.is_empty()).then(|| format!("{:x}", Sha256::digest(&self.pcm)));
        let skipped = opts.svg_only && !opts.steps && !self.events.is_empty();
        let mut result = json!({
            "sample_rate":opts.sample_rate,"channels":2,"clip":opts.clip,
            "tracks":tracks,"selected_tracks":selected,"event_count":self.events.len(),
            "sample_calls":self.sample_calls,"frames":self.pcm.len()/8,"pcm_bytes":self.pcm.len(),
            "pcm_sha256":hash,"peak":(!skipped).then_some(self.peak),
            "clipped_frames":(!skipped).then_some(self.clipped_frames),
            "cache_hits":self.cache_hits,"optimized_events":self.optimized_events,
            "events":self.events.iter().map(|e|json!({"index":e.index,"track":e.track,
                "start_frame":e.start,"frames":e.frames,"channels":e.channels,"offset":e.at,
                "status":if e.channels.is_some(){"sampled"}else{"skipped"},"calls":e.calls})).collect::<Vec<_>>()
        });
        if skipped {
            result["skipped_events"] =
                json!(self.events.iter().filter(|e| e.channels.is_none()).count());
        }
        result
    }
}

fn type_error(at: usize, message: impl Into<String>) -> Error {
    Error::new(at, "E_TYPE", message)
}
fn finite(v: &Value) -> Option<f64> {
    v.as_num().filter(|x| x.is_finite())
}
fn integer(v: &Value) -> Option<u64> {
    finite(v)
        .filter(|&x| (0.0..9007199254740992.).contains(&x) && x.trunc() == x)
        .map(|x| x as u64)
}

fn signature(op: &str) -> (&'static [&'static str], &'static [f64]) {
    match op {
        "sine" | "saw" | "triangle" => (&["freq"], &[]),
        "square" => (&["freq", "duty"], &[0.5]),
        "white" | "pink" => (&["seed"], &[0.]),
        "fade" => (&["wave", "duration", "attack", "release"], &[0.005, 0.02]),
        "envelope" => (&["table"], &[]),
        "gain" => (&["wave", "value"], &[]),
        "mix" => (&["wave"], &[]),
        "pan" => (&["mono", "position"], &[]),
        "stereo" => (&["mono", "mono"], &[]),
        "lowpass" | "highpass" => (&["wave", "cutoff", "q"], &[0.707]),
        "bandpass" | "notch" => (&["wave", "cutoff", "q"], &[1.]),
        "delay" => (&["wave", "delay", "feedback", "mix"], &[0., 0.5]),
        "reverb" => (&["wave", "rt60", "mix"], &[1.5, 0.25]),
        "sample" => (&["table", "rate"], &[0.]),
        _ => unreachable!(),
    }
}

fn valid(kind: &str, x: f64, rate: f64) -> bool {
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

fn table(vm: &mut Vm, op: &str, args: &[Value], at: usize) -> Result<(Samples, usize)> {
    if let ("sample", Value::Typed(data)) = (op, &args[0]) {
        if !matches!(data.kind, 'f' | 'd') || data.is_empty() {
            return Err(type_error(
                at,
                "sample expects a nonempty Float32Array or Float64Array",
            ));
        }
        let channels = match args.get(2) {
            None | Some(Value::Undefined) | Some(Value::Num(1.)) => 1,
            Some(Value::Num(2.)) => 2,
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
    let Value::Array(data) = &args[0] else {
        return Err(invalid());
    };
    let data = data.borrow();
    let first = data.first().ok_or_else(invalid)?;
    let pairs = op == "envelope" || matches!(first, Value::Array(_));
    vm.charge(at, data.len(), data.len() * if pairs { 96 } else { 16 })?;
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
            let Value::Array(row) = item else {
                return Err(invalid());
            };
            let row = row.borrow();
            let [x, y] = row.as_slice() else {
                return Err(invalid());
            };
            let (x, y) = (
                finite(x).ok_or_else(invalid)?,
                finite(y).ok_or_else(invalid)?,
            );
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

fn construct(
    vm: &mut Vm,
    op: &'static str,
    mut args: Vec<Value>,
    at: usize,
    id: usize,
) -> Result<Wave> {
    let (kinds, defaults) = signature(op);
    let n = if op == "mix" {
        args.len().max(1)
    } else {
        kinds.len()
    };
    let required = n - defaults.len();
    let packed = op == "sample" && matches!(args.first(), Some(Value::Typed(_)));
    let maximum = if packed { 3 } else { n };
    if args.len() < required || args.len() > maximum {
        return Err(type_error(
            at,
            format!("Incorrect number of arguments to {op}"),
        ));
    }
    vm.charge(at, maximum, 256 + 16 * maximum)?;
    let rate = vm.options.sample_rate as f64;
    let mut data = None;
    let mut channels = 1;
    let mut sequential = matches!(
        op,
        "lowpass" | "highpass" | "bandpass" | "notch" | "pink" | "delay" | "reverb"
    );
    args.resize(n.max(args.len()), Value::Undefined);
    for i in 0..n {
        let kind = kinds[i % kinds.len()];
        if kind == "table" {
            let result = table(vm, op, &args, at)?;
            data = Some(result.0);
            channels = result.1;
            continue;
        }
        if i >= required && matches!(args[i], Value::Undefined) {
            args[i] = Value::Num(if kind == "rate" {
                rate
            } else {
                defaults[i - required]
            });
        }
        let v = &args[i];
        if let Value::Wave(w) = v {
            sequential |= w.sequential;
        }
        if matches!(kind, "wave" | "mono") {
            vm.callback(v, at)?;
        } else if matches!(
            kind,
            "freq" | "duty" | "value" | "position" | "cutoff" | "q"
        ) && crate::builtins::callable(v)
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
        spectrum: None,
        id,
        fingerprint: Default::default(),
        recipe: Default::default(),
    })
}

pub fn invoke(
    vm: &mut Vm,
    name: &str,
    args: Vec<Value>,
    receiver: Value,
    at: usize,
) -> Result<Value> {
    match name {
        "read" => vm.read_wav(args, at),
        "wave" => {
            if let Value::Wave(w) = receiver {
                if let Some(spectrum) = &w.spectrum {
                    let s = args.first().and_then(finite).ok_or_else(|| {
                        type_error(
                            at,
                            "mdct The waveform expects a finite local time in seconds",
                        )
                    })?;
                    return Ok(Value::Num(spectrum.sample(vm, s)?));
                }
                return graph::read(vm, &w, args, at);
            }
            Err(type_error(at, "Invalid waveform"))
        }
        "noise" => {
            let invalid = || {
                type_error(
                    at,
                    "The noise index and seed must be nonnegative safe integers",
                )
            };
            if !(1..=2).contains(&args.len()) {
                return Err(type_error(
                    at,
                    "noise expects a sample index and an optional seed",
                ));
            }
            let index = integer(&args[0]).ok_or_else(invalid)?;
            let seed = if args.len() == 2 {
                integer(&args[1]).ok_or_else(invalid)?
            } else {
                0
            };
            Ok(Value::Num(dsp::noise(index, seed)))
        }
        _ => {
            let id = vm.audio.next_id;
            vm.audio.next_id += 1;
            let wave = if name == "mdct" {
                if args.len() != 1 {
                    return Err(type_error(at, "mdct expects one spectral data set"));
                }
                let spectrum = mdct::prepare(vm, &args[0], at)?;
                Wave {
                    name: format!("mdct[{id}]"),
                    op: "mdct",
                    args: vec![],
                    sequential: false,
                    data: None,
                    channels: 1,
                    spectrum: Some(spectrum),
                    id,
                    fingerprint: Default::default(),
                    recipe: Default::default(),
                }
            } else {
                let op = *EXPORTS
                    .iter()
                    .find(|&&op| op == name)
                    .ok_or_else(|| type_error(at, format!("Unknown audio function {name}")))?;
                construct(vm, op, args, at, id)?
            };
            Ok(Value::Wave(Rc::new(wave)))
        }
    }
}

impl Wave {
    /// Only immutable declarations are cache keys. Reading a filter never
    /// serializes its delay lines or the mutable state of a previous event.
    pub(crate) fn cache_inputs(&self) -> Option<(String, Vec<Value>)> {
        if self.spectrum.is_some() {
            return None;
        }
        Some((self.fingerprint().clone(), self.args.clone()))
    }

    fn fingerprint(&self) -> &String {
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

#[cfg(test)]
mod tests;

#[cfg(test)]
mod packed_tests;
