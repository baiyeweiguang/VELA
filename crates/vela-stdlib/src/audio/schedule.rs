//! Scheduling and materialization of an audio track. All host calls use
//! the current execution; a reader and its mutable DSP state belong to one event.
use super::{
    frame_at,
    graph::{sample_error, Reader, Step},
    mix::AudioEvent,
    noise, reuse,
    wave::{construct, finite, integer, type_error, Wave},
};
use crate::{
    binding::{Flow, Host, Sink},
    clock::{parse_time, seconds},
    host::Options,
    value::Value,
    Error, Result,
};
use num_rational::BigRational;
use serde_json::{json, Value as Json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    ops::Range,
    rc::{Rc, Weak},
};

pub type Output = (usize, Vec<f32>);
type Callback<H> = Value<<H as Host>::T>;
pub trait Kernel<H: Host>: Sized {
    fn new(vm: &H, callback: &Callback<H>) -> Option<Box<Self>>;
    fn storage(&self) -> usize;
    /// Consume a pure mono column in order after the first checked call.
    /// The remaining suffix (including any step boundary) is interpreted.
    fn columns(
        &mut self,
        _vm: &mut H,
        _range: Range<usize>,
        _rate: f64,
        _write: impl FnMut(usize, f64) -> Result<()>,
    ) -> Result<usize> {
        Ok(0)
    }
    fn accelerated(&self) -> bool;
    fn sample(
        &mut self,
        vm: &mut H,
        callback: &Callback<H>,
        t: f64,
        index: usize,
        at: usize,
    ) -> Result<Callback<H>>;
}
pub trait Blocks<H: Host> {
    fn new(vm: &H, callback: &Callback<H>, epoch: Option<usize>, independent: bool) -> Self;
    fn can_split(&self) -> bool;
    fn block(
        &mut self,
        vm: &mut H,
        range: Range<usize>,
        run: impl FnOnce(&mut H) -> Result<Output>,
    ) -> Result<Output>;
}
pub trait Sampling: Host {
    fn replaying(&self) -> bool;
    type Kernel: Kernel<Self>;
    type Blocks: Blocks<Self>;
    type Store: Clone;
    fn track(&self) -> &Track<Self>;
    fn track_mut(&mut self) -> &mut Track<Self>;
    fn options_mut(&mut self) -> &mut Options;
    fn duration(&self) -> Option<f64>;
    fn visual_frame(&self) -> bool;
    fn absolute(&self) -> bool;
    fn set_time(&self, t: f64);
    fn isolated<R>(
        &mut self,
        callback: &Callback<Self>,
        at: usize,
        stream_offset: Option<u64>,
        run: impl FnOnce(&mut Self) -> Result<R>,
    ) -> Result<R>;
    fn inspect(
        f: &<Self::T as crate::value::Types>::Closure,
        pending: &mut Vec<Callback<Self>>,
    ) -> bool;
    fn key(&self, callback: &Callback<Self>, frames: usize) -> Option<[u8; 32]>;
    fn hits(&self, callback: &Callback<Self>) -> usize;
    fn batch(&mut self);
    fn event(&mut self, kind: &str, name: &str, at: usize);
    fn read_wav(
        &mut self,
        args: &[Callback<Self>],
        at: usize,
    ) -> Result<(Callback<Self>, u32, usize)>;
}
type Schedule<H> = Reader<Callback<H>, Box<<H as Sampling>::Kernel>>;
pub struct Track<H: Sampling> {
    record: super::Record,
    pub blocks: Option<H::Store>,
    reuse: reuse::Cache,
    pub reuse_stats: reuse::Stats,
    repeated: HashMap<[u8; 32], Repeated>,
    source_start: Option<usize>,
    next_id: usize,
    readers: HashMap<usize, (Weak<Wave<Callback<H>>>, Schedule<H>)>,
    active: HashSet<usize>,
}

impl<H: Sampling> Track<H> {
    /// Select absolute sample boundaries before the first event is evaluated.
    pub fn select(
        &mut self,
        start: BigRational,
        duration: Option<BigRational>,
        rate: usize,
        blocks: Option<H::Store>,
    ) -> Result<Option<usize>> {
        let (first, last) = super::window(start, duration, rate)?;
        self.first_frame = first;
        self.last_frame = last;
        self.windowed = true;
        self.blocks = blocks;
        Ok(last.map(|n| n - first))
    }
    /// A literal bound may be known before a later duration statement.
    pub fn bound(&mut self, t: f64, rate: usize) {
        if self.windowed && self.last_frame.is_none() && t.is_finite() && t > 0. {
            self.last_frame = Some(frame_at(seconds(t), rate));
        }
    }
    /// Cached data is interleaved, always mono or stereo. Never publish
    /// a partial block or advance reuse counters for a rejected hit.
    pub fn restore(&mut self, samples: &[f32], frames: usize) -> Option<Output> {
        let channels = samples.len().checked_div(frames)?;
        if !(1..=2).contains(&channels) || samples.len() != frames * channels {
            return None;
        }
        self.reused_frames += frames;
        Some((channels, samples.to_vec()))
    }
    /// Keep committed PCM, events and counters available for diagnostics.
    /// Pending readers may hold large delay lines even if compilation failed.
    pub fn release_working_set(&mut self) {
        self.readers = HashMap::new();
        self.active = HashSet::new();
        self.repeated = HashMap::new();
        self.reuse = reuse::Cache::default();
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
        if self.windowed {
            result["first_frame"] = json!(self.first_frame);
            result["sampled_frames"] = json!(self.sampled_frames);
            result["reused_frames"] = json!(self.reused_frames);
        }
        if skipped {
            result["skipped_events"] =
                json!(self.events.iter().filter(|e| e.channels.is_none()).count());
        }
        result
    }
}

impl<H: Sampling> Default for Track<H> {
    fn default() -> Self {
        Self {
            record: Default::default(),
            blocks: Default::default(),
            reuse: Default::default(),
            reuse_stats: Default::default(),
            repeated: Default::default(),
            source_start: None,
            next_id: Default::default(),
            readers: Default::default(),
            active: Default::default(),
        }
    }
}
impl<H: Sampling> Track<H> {
    pub fn has_readers(&self) -> bool {
        !self.readers.is_empty()
    }
}
impl<H: Sampling> std::ops::Deref for Track<H> {
    type Target = super::Record;
    fn deref(&self) -> &Self::Target {
        &self.record
    }
}
impl<H: Sampling> std::ops::DerefMut for Track<H> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.record
    }
}
pub fn invoke<H: Sampling>(
    vm: &mut H,
    name: &'static str,
    args: Vec<Callback<H>>,
    at: usize,
) -> Result<Callback<H>> {
    if name == "pcm" {
        let [duration, wave, ..] = args.as_slice() else {
            return Err(type_error(
                at,
                "pcm expects duration, waveform and optional channels and begin",
            ));
        };
        if !wave.callable() || args.len() > 4 {
            return Err(type_error(at, "Expected a waveform callback"));
        }
        let channels = match args.get(2) {
            None | Some(Value::Undefined) => 1,
            Some(v) => integer(v)
                .filter(|n| matches!(n, 1 | 2))
                .ok_or_else(|| type_error(at, "PCM needs one or two channels"))?,
        };
        // Quantize both endpoints in the adapter. The resulting PCM table
        // always has a fixed length, including when moved to a new start.
        let origin = match args.get(3) {
            None | Some(Value::Undefined) => (0., 0),
            Some(begin) => boundary(vm, begin, at, None)?,
        };
        let (_, frames) = boundary(vm, duration, at, Some(origin))?;
        vm.budget().charge(at, 5, 512)?;
        return Ok(Value::object(
            [
                (
                    "sampleRate".into(),
                    Value::Num(vm.options().sample_rate as f64),
                ),
                ("frames".into(), Value::Num(frames as f64)),
                ("channels".into(), Value::Num(channels as f64)),
                ("wave".into(), wave.clone()),
                ("read".into(), Value::Native("pcm.read".into())),
            ]
            .into(),
        ));
    }
    if name == "float32" {
        return super::source::pack(vm, &args, at);
    }
    if name == "noise" {
        let invalid = || {
            type_error(
                at,
                "The noise index and seed must be nonnegative safe integers",
            )
        };
        let (index, seed) = match args.as_slice() {
            [index] => (index, 0),
            [index, seed] => (index, integer(seed).ok_or_else(invalid)?),
            _ => {
                return Err(type_error(
                    at,
                    "noise expects a sample index and an optional seed",
                ))
            }
        };
        return Ok(Value::Num(noise(integer(index).ok_or_else(invalid)?, seed)));
    }
    // File access stays on the host. A decoded WAV is an ordinary table
    // with the same read protocol and parameter validation as sample().
    let (name, args) = if name == "read" {
        let (samples, rate, channels) = vm.read_wav(&args, at)?;
        (
            "sample",
            vec![
                samples,
                Value::Num(rate as f64),
                Value::Num(channels as f64),
            ],
        )
    } else {
        (name, args)
    };
    let id = vm.track().next_id;
    vm.track_mut().next_id += 1;
    let wave = construct(vm, name, args, at, id)?;
    Ok(Value::Wave(Rc::new(wave)))
}

pub fn read<H: Sampling>(
    wave: &Rc<Wave<Callback<H>>>,
    vm: &mut H,
    args: Vec<Callback<H>>,
    at: usize,
) -> Result<Callback<H>> {
    wave.read(vm, args, at, direct)
}

fn prepare_event<H: Sampling>(
    reader: &mut Schedule<H>,
    vm: &mut H,
    frames: usize,
    at: usize,
) -> Result<()> {
    vm.budget()
        .charge(at, reader.cost.saturating_mul(frames), 0)?;
    // Direct reads of a wave can interleave with arbitrary user code.
    // Only freeze captures for a complete event with no opaque siblings.
    if frames < 8 {
        return Ok(());
    }
    let mut bytes = 0usize;
    for node in &mut reader.nodes {
        if let Step::Callback(parent, arg, slot) = &mut node.op {
            let parent = parent
                .upgrade()
                .ok_or_else(|| sample_error(at, "Expired waveform"))?;
            let Some(plan) = H::Kernel::new(vm, &parent.args[*arg]) else {
                for other in &mut reader.nodes {
                    if let Step::Callback(_, _, slot) = &mut other.op {
                        *slot = None;
                    }
                }
                return Ok(());
            };
            bytes = bytes.saturating_add(plan.storage());
            // Bound plan construction as well as execution for large DAGs.
            if bytes
                > vm.budget()
                    .limits
                    .allocation
                    .saturating_sub(vm.budget().allocated)
            {
                return vm.budget().charge(at, 0, bytes);
            }
            *slot = Some(plan);
        }
    }
    if bytes > 0 {
        vm.budget().charge(at, 0, bytes)?;
    }
    Ok(())
}

fn tick<H: Sampling>(
    r: &mut Schedule<H>,
    vm: &mut H,
    s: f64,
    n: usize,
    at: usize,
) -> Result<([f64; 2], usize)> {
    r.tick(
        vm.options().sample_rate as f64,
        s,
        n,
        at,
        |arg, plan| match plan {
            Some(p) => p.sample(vm, arg, s, n, at),
            None => vm.call(arg.clone(), vec![Value::Num(s), Value::Num(n as f64)], at),
        },
    )
}

fn direct<H: Sampling>(
    vm: &mut H,
    w: &Rc<Wave<Callback<H>>>,
    args: Vec<Callback<H>>,
    at: usize,
) -> Result<Callback<H>> {
    let invalid = || {
        type_error(
            at,
            "A waveform expects a finite time in seconds and an optional sample index",
        )
    };
    if !(1..=2).contains(&args.len()) {
        return Err(invalid());
    }
    let s = finite(&args[0]).ok_or_else(invalid)?;
    let rate = vm.options().sample_rate as f64;
    let n = if args.len() == 2 {
        integer(&args[1])
            .ok_or_else(|| type_error(at, "Sample index must be a nonnegative safe integer"))?
            as usize
    } else if s.abs() < 9007199254740992. / rate {
        (s * rate + 0.5).floor() as usize
    } else {
        usize::MAX
    };
    let nested = vm.track().active.contains(&w.id);
    if w.sequential
        && (n as f64 >= 9007199254740992.
            || s != n as f64 / rate
            || n != 0
                && (nested
                    || vm
                        .track()
                        .readers
                        .get(&w.id)
                        .is_none_or(|(_, r)| r.next != n)))
    {
        return Err(type_error(
            at,
            "Read stateful waveforms sequentially from time 0 at the sample rate",
        ));
    }
    let mut reader = match vm.track_mut().readers.remove(&w.id) {
        Some((_, r)) if !w.sequential || n != 0 => r,
        _ => {
            if w.sequential || vm.track().readers.len() >= 16 {
                vm.track_mut()
                    .readers
                    .retain(|_, (owner, _)| owner.strong_count() != 0);
            }
            Reader::new(vm, w, at, None)?
        }
    };
    vm.budget().charge(at, reader.cost, 0)?;
    if !nested {
        vm.track_mut().active.insert(w.id);
    }
    let result = tick(&mut reader, vm, s, n, at);
    if !nested {
        vm.track_mut().active.remove(&w.id);
        vm.track_mut()
            .readers
            .insert(w.id, (Rc::downgrade(w), reader));
    }
    let (x, c) = result?;
    if c == 2 {
        vm.budget().capacity(2, at, 2)?;
        Ok(Value::array(x.map(Value::Num).to_vec()))
    } else {
        Ok(Value::Num(x[0]))
    }
}
fn boundary<H: Sampling>(
    vm: &mut H,
    v: &Callback<H>,
    at: usize,
    origin: Option<(f64, usize)>,
) -> Result<(f64, usize)> {
    let begin = origin.is_none();
    let rate = vm.options().sample_rate;
    if let Value::Str(s) = v {
        vm.budget().charge(at, 1 + s.chars().count() / 64, 0)?;
    }
    if let Some(t) = parse_time(v).filter(|&t| t.is_finite() && t >= 0.) {
        let (offset, first) = origin.unwrap_or_default();
        let end = frame_at(seconds(offset) + seconds(t), rate);
        if begin
            && !vm.track().windowed
            && !vm.visual_frame()
            && end > vm.budget().limits.audio_frames
        {
            return Err(vm.budget().exceeded(at, "audio_frames", end));
        }
        if end > first || begin {
            return Ok((t, end - first));
        }
    }
    let mut e = Error::new(
        at,
        "E_AUDIO_TIME",
        if begin {
            "begin must be a nonnegative time"
        } else {
            "Audio duration must span at least one sample frame"
        },
    );
    e.details.insert("sample_rate".into(), rate.into());
    e.details.insert(
        "parameter".into(),
        if begin { "begin" } else { "duration" }.into(),
    );
    if matches!(v, Value::Num(_) | Value::Str(_)) {
        e.details.insert(
            "declared".into(),
            v.text().chars().take(100).collect::<String>().into(),
        );
    }
    Err(e)
}

fn track_id<H: Sampling>(vm: &mut H, v: &Callback<H>, at: usize) -> Result<usize> {
    let n = if let Value::Str(s) = v {
        vm.budget().charge(at, 1 + s.chars().count() / 64, 0)?;
        s.parse::<f64>().ok()
    } else {
        v.as_num()
    };
    if let Some(x) = n.filter(|&x| (0.0..256.).contains(&x) && x.fract() == 0.) {
        return Ok(x as usize);
    }
    let mut e = Error::new(
        at,
        "E_SOUND_SYNTAX",
        "Track ID must be an integer from 0 to 255",
    );
    e.details.insert("parameter".into(), "track".into());
    Err(e)
}

fn parameters<H: Sampling>(
    vm: &mut H,
    fields: &[H::Field],
    env: &H::Env,
    at: usize,
) -> Result<(
    usize,
    usize,
    usize,
    Callback<H>,
    super::source::Source<H::T>,
)> {
    let mut positional = Vec::new();
    let mut begin = None;
    let mut track = None;
    for (key, v, pos) in vm.fields(fields, env, None)? {
        match key.as_deref() {
            None => positional.push((v, pos)),
            Some("track") if track.is_none() => {
                track = Some(track_id(vm, &v, pos)?);
            }
            Some("begin") if begin.is_none() => begin = Some((v, pos)),
            Some(k) => {
                let mut err = Error::new(
                    pos,
                    "E_SOUND_SYNTAX",
                    "sound! accepts begin and track at most once",
                );
                err.details.insert("parameter".into(), k.into());
                return Err(err);
            }
        }
    }
    if positional.len() != 1 {
        return Err(Error::new(
            at,
            "E_SOUND_SYNTAX",
            "Expected sound! source [begin=time] [track=index]",
        ));
    }
    let (value, pos) = positional.pop().unwrap();
    let source = super::source::Source::bind(&value, pos)?;
    let (offset, start) = match begin {
        Some((v, p)) => boundary(vm, &v, p, None)?,
        None => (0., 0),
    };
    let frames = source.duration(offset, start, vm.options().sample_rate)?;
    Ok((track.unwrap_or(0), start, frames, value, source))
}
fn audio_end<H: Sampling>(vm: &H) -> usize {
    if vm.visual_frame() {
        return 0;
    }
    vm.track()
        .last_frame
        .or_else(|| {
            if !vm.track().windowed {
                return None;
            }
            vm.duration()
                .map(|t| frame_at(seconds(t), vm.options().sample_rate))
        })
        .unwrap_or(usize::MAX)
}

impl Sink {
    pub fn emit<H: Sampling>(
        self,
        vm: &mut H,
        fields: &[H::Field],
        body: Option<&H::Block>,
        env: &H::Env,
        at: usize,
    ) -> Result<Flow<H::T>> {
        if body.is_some() {
            return Err(Error::new(
                at,
                "E_SOUND_SYNTAX",
                "sound! accepts a PCM source and optional begin and track, without children",
            ));
        }
        emit(vm, fields, env, at)?;
        Ok(Flow::Next)
    }
}

/// Replaying a visual fragment
/// must execute the argument expressions (including local writes) in order.
/// Only the already-bound event, its read callbacks and PCM are skipped.
pub fn emit<H: Sampling>(vm: &mut H, fields: &[H::Field], env: &H::Env, at: usize) -> Result<()> {
    if vm.depth() == 0 || vm.state().active() {
        return Err(Error::new(
            at,
            "E_AUDIO_CONTEXT",
            "sound! must be inside 2D SVG content",
        ));
    }
    let index = vm.track().events.len();
    let mut track_id = None;
    let result = (|| {
        let (track, start, frames, wave, source) = parameters(vm, fields, env, at)?;
        if vm.replaying() && vm.options().svg_only && !vm.options().observe && !vm.options().steps {
            vm.stats().add("fragment_sounds_skipped", 1);
            return Ok(());
        }
        track_id = Some(track);
        if index >= vm.budget().limits.audio_events {
            return Err(vm.budget().exceeded(at, "audio_events", index + 1));
        }
        let stop = start.saturating_add(frames);
        let pcm_start = start.max(vm.track().first_frame);
        let end = stop.min(audio_end(vm));
        let length = end.saturating_sub(vm.track().first_frame);
        if length > vm.budget().limits.audio_frames {
            return Err(vm.budget().exceeded(at, "audio_frames", length));
        }
        let skip = vm.options().svg_only && !vm.options().steps || end <= pcm_start;
        let selected = if skip { 0 } else { end - pcm_start };
        let bytes = (192 + 8 * vm.stack().len()).saturating_add(selected.saturating_mul(8));
        vm.budget().charge(at, 1, bytes)?;
        let (channels, pcm) = if skip {
            (None, vec![])
        } else {
            let range = (pcm_start - start)..(end - start);
            let work = range.len();
            let count = vm.track().sample_calls.saturating_add(work);
            if count > vm.budget().limits.audio_samples {
                return Err(vm.budget().exceeded(at, "audio_samples", count));
            }
            vm.track_mut().sample_calls = count;
            let sampled = vm.track().sampled_frames;
            let reused = vm.track().reused_frames;
            let previous = vm.track_mut().source_start.replace(start);
            let result = isolate(vm, &source.read, at, false, |vm| {
                source.render(vm, &wave, range)
            });
            vm.track_mut().source_start = previous;
            let (channels, pcm) = result?;
            if sampled == vm.track().sampled_frames && reused == vm.track().reused_frames {
                vm.track_mut().sampled_frames += work;
            }
            (Some(channels), pcm)
        };
        let event = AudioEvent {
            at,
            index,
            file: vm.file(),
            track,
            start,
            frames,
            channels,
            pcm,
            pcm_start,
            calls: vm.stack().clone(),
            call_files: vm.call_files().clone(),
        };
        vm.track_mut().events.push(event);
        vm.event("sound", "sound!", at);
        Ok(())
    })();
    result.map_err(|mut e: Error| {
        e.details.insert("event_index".into(), index.into());
        if let Some(track) = track_id {
            e.details.insert("track".into(), track.into());
        }
        e
    })
}
/// Library-side adapter. The scheduler sees the same structural PCM record
/// and invokes the same read method as for an authored source.
pub(crate) fn read_pcm<H: Sampling>(
    vm: &mut H,
    receiver: Callback<H>,
    args: &[Callback<H>],
    at: usize,
) -> Result<Callback<H>> {
    use super::source::{floats, index};
    let (Value::Object(record), [start, count]) = (receiver, args) else {
        return Err(type_error(at, "Expected pcm.read(start,count)"));
    };
    let (start, count) = (index(start, at)?, index(count, at)?);
    let record = record.borrow();
    let field = |key: &str| {
        record
            .get(key)
            .cloned()
            .ok_or_else(|| type_error(at, "Invalid PCM adapter"))
    };
    let wave = field("wave")?;
    let frames = index(&field("frames")?, at)?;
    let channels = index(&field("channels")?, at)?;
    drop(record);
    if !wave.callable() || !(1..=2).contains(&channels) || start > frames || count > frames - start
    {
        return Err(sample_error(at, "Invalid PCM read range or format"));
    }
    if count == 0 {
        return floats(std::iter::empty(), at);
    }
    let seek = seekable::<H>(&wave);
    let work = if seek { count } else { start + count };
    let additional = if vm.track().source_start.is_some() {
        work - count
    } else {
        work
    };
    let total = vm.track().sample_calls.saturating_add(additional);
    if total > vm.budget().limits.audio_samples {
        return Err(vm.budget().exceeded(at, "audio_samples", total));
    }
    vm.track_mut().sample_calls = total;
    vm.budget().charge(at, 0, count.saturating_mul(8))?;
    let epoch = vm.track().source_start.unwrap_or(0);
    let (width, data) = isolate(vm, &wave, at, seek, |vm| {
        render(vm, &wave, at, epoch, frames, start..start + count, seek)
    })?;
    if width != channels {
        let mut err = sample_error(at, "Waveform and PCM channel counts differ");
        err.details.insert("sample_index".into(), start.into());
        err.details
            .insert("global_frame".into(), epoch.saturating_add(start).into());
        err.details.insert(
            "sample_time".into(),
            (start as f64 / vm.options().sample_rate as f64).into(),
        );
        return Err(err);
    }
    vm.budget().charge(at, work, 0)?;
    floats(data.into_iter().map(f64::from), at)
}
/// Split only independently addressable waveforms. A causal graph needs a
/// single uninterrupted reader from local sample zero through the last
/// requested sample. Discard the prefix as it runs, without storing or mixing it.
fn render<H: Sampling>(
    vm: &mut H,
    wave: &Callback<H>,
    at: usize,
    start: usize,
    frames: usize,
    range: Range<usize>,
    seek: bool,
) -> Result<(usize, Vec<f32>)> {
    let absolute = vm.absolute();
    let epoch = absolute.then_some(start);
    let set_epoch = |vm: &H| {
        if let Some(start) = epoch {
            vm.set_time(start as f64 / vm.options().sample_rate as f64);
        }
    };
    set_epoch(vm);
    let mut plan = H::Blocks::new(vm, wave, epoch, seek);
    let result = (|| {
        let mut first = range.start;
        let mut channels = 0;
        let mut output = Vec::new();
        let optimized = vm.track().optimized_events;
        while first < range.end {
            if vm.budget().cancel.is_some() && vm.track().blocks.is_some() {
                vm.budget().charge(at, 0, 0)?;
            }
            let end = if plan.can_split() {
                // The edge blocks never evaluate outside the requested window.
                range.end.min((first / 1024 + 1) * 1024)
            } else {
                range.end
            };
            let begin = if seek { first } else { 0 };
            let complete = first == 0 && end == frames;
            let (width, data) = plan.block(vm, first..end, |vm| {
                if complete && !absolute && vm.track().source_start.is_some() {
                    return event_samples(vm, wave.clone(), at, start, frames);
                }
                let data = sample_event(vm, wave.clone(), at, start, begin..end, first, false);
                set_epoch(vm);
                data
            })?;
            if channels != 0 && channels != width {
                let mut error = Error::new(
                    at,
                    "E_AUDIO_SAMPLE",
                    "Audio channel count changed within one event",
                );
                error.details.insert("sample_index".into(), first.into());
                error.details.insert(
                    "sample_time".into(),
                    (first as f64 / vm.options().sample_rate as f64).into(),
                );
                error
                    .details
                    .insert("global_frame".into(), (start + first).into());
                return Err(error);
            }
            channels = width;
            if first == range.start && end == range.end {
                return Ok((channels, data));
            }
            if output.is_empty() {
                output.reserve_exact(range.len() * channels);
            }
            output.extend(data);
            first = end;
        }
        vm.track_mut().optimized_events = vm.track().optimized_events.min(optimized + 1);
        Ok((channels, output))
    })();
    result
}

#[derive(Copy, Clone)]
struct Repeated {
    index: usize,
    steps: usize,
    bytes: usize,
}

/// Refer to an already committed event, so the cache never owns a second
/// copy of a waveform or any lexical state. The mixed track, absolute offset
/// and event context are independent of local waveform sampling.
fn event_samples<H: Sampling>(
    vm: &mut H,
    wave: Callback<H>,
    at: usize,
    start: usize,
    frames: usize,
) -> Result<(usize, Vec<f32>)> {
    // A hit replays the call budget, but cannot replay cancellation polls.
    let key = if frames >= 8 && vm.options().numeric && vm.budget().cancel.is_none() {
        vm.key(&wave, frames)
    } else {
        None
    };
    if let Some(hit) = key
        .as_ref()
        .and_then(|key| vm.track().repeated.get(key))
        .filter(|hit| hit.index < vm.track().events.len())
        .copied()
    {
        if hit.steps <= vm.budget().limits.steps.saturating_sub(vm.budget().steps)
            && hit.bytes
                <= vm
                    .budget()
                    .limits
                    .allocation
                    .saturating_sub(vm.budget().allocated)
        {
            let (index, steps, bytes) = (hit.index, hit.steps, hit.bytes);
            vm.budget().charge(at, steps, bytes)?;
            vm.track_mut().cache_hits += 1;
            vm.track_mut().reused_frames += frames;
            vm.track_mut().optimized_events += usize::from(vm.options().numeric);
            let event = &vm.track().events[index];
            return Ok((event.channels.unwrap(), event.pcm.clone()));
        }
    }
    let before = (vm.budget().steps, vm.budget().allocated);
    let result = sample_event(vm, wave, at, start, 0..frames, 0, true)?;
    if let Some(key) = key.filter(|_| vm.track().repeated.len() < 1024) {
        let index = vm.track().events.len();
        let (steps, bytes) = (
            vm.budget().steps - before.0,
            vm.budget().allocated - before.1,
        );
        vm.track_mut().repeated.insert(
            key,
            Repeated {
                index,
                steps,
                bytes,
            },
        );
    }
    Ok(result)
}

fn sample_event<H: Sampling>(
    vm: &mut H,
    wave: Callback<H>,
    at: usize,
    start: usize,
    range: Range<usize>,
    retain: usize,
    complete: bool,
) -> Result<(usize, Vec<f32>)> {
    let frames = range.len();
    let mut reuse = reuse::Plan::default();
    let mut reader = match &wave {
        Value::Wave(w) if w.is_graph() => {
            // A very short event costs less to render than to fingerprint.
            let enabled =
                complete && vm.options().numeric && vm.budget().cancel.is_none() && frames >= 32;
            let mut recipes = Vec::new();
            let mut plan = Reader::new(vm, w, at, enabled.then_some(&mut recipes))?;
            prepare_event(&mut plan, vm, frames, at)?;
            vm.track_mut().optimized_events += usize::from(vm.options().numeric);
            // Charge and validate the original schedule, even for a complete hit.
            if enabled {
                let track = vm.track_mut();
                if let Some(index) = reuse.prepare(
                    &mut track.reuse,
                    &mut track.reuse_stats,
                    &track.record.events,
                    &mut plan.nodes,
                    recipes,
                    frames,
                ) {
                    vm.track_mut().cache_hits += 1;
                    vm.track_mut().reused_frames += frames;
                    let event = &vm.track().events[index];
                    let channels = event.channels.unwrap();
                    return Ok((channels, event.pcm[..frames * channels].to_vec()));
                }
                plan.seal_layout();
            }
            Some(plan)
        }
        _ => None,
    };
    let rate = vm.options().sample_rate as f64;
    let mut scalar = if reader.is_none() && frames >= 8 {
        H::Kernel::new(vm, &wave)
    } else {
        None
    };
    if let Some(plan) = &mut scalar {
        vm.budget().charge(at, 0, plan.storage())?;
    }
    let start_calls = vm.hits(&wave);
    let mut channels = 0;
    let mut pcm = Vec::new();
    vm.track_mut().sampled_frames += frames;
    let selected = range.end - retain;
    let context = |mut e: Error, n: usize| {
        e.details.insert("sample_index".into(), n.into());
        e.details
            .insert("sample_time".into(), (n as f64 / rate).into());
        e.details.insert("global_frame".into(), (start + n).into());
        e
    };
    let mut append = |n: usize, c: usize, x: f64, count: usize| {
        let rounded = x as f32;
        if !rounded.is_finite() {
            return Err(super::graph::invalid_channel(at, c));
        }
        if n == retain && c == 0 {
            pcm.reserve_exact(selected * count);
        }
        if n >= retain {
            pcm.push(rounded);
        }
        Ok(())
    };
    let first = range.start;
    let mut remaining = range;
    while let Some(n) = remaining.next() {
        if n % 256 == 0 && vm.budget().cancel.is_some() {
            vm.budget().charge(at, 0, 0)?;
        }
        if vm.absolute() {
            vm.set_time((start + n) as f64 / rate);
        }
        let t = n as f64 / rate;
        let sample = (|| {
            let (values, count) = if let Some(r) = reader.as_mut() {
                let sample = tick(r, vm, t, n, at)?;
                reuse.record(&r.slots);
                sample
            } else {
                let v = if let Some(plan) = &mut scalar {
                    plan.sample(vm, &wave, t, n, at)?
                } else {
                    vm.call(wave.clone(), vec![Value::Num(t), Value::Num(n as f64)], at)?
                };
                super::graph::sample(&v, at, channels)?
            };
            channels = count;
            for (c, &x) in values[..count].iter().enumerate() {
                append(n, c, x, count)?;
            }
            Ok(())
        })();
        sample.map_err(|e| context(e, n))?;
        if n == first && channels == 1 && !vm.absolute() {
            if let Some(plan) = &mut scalar {
                remaining.start += plan.columns(vm, remaining.clone(), rate, |i, x| {
                    append(i, 0, x, 1).map_err(|e| context(e, i))
                })?;
            }
        }
    }
    if reader.is_none()
        && frames > 2
        && (scalar.is_some_and(|plan| plan.accelerated())
            || vm.hits(&wave).saturating_sub(start_calls) >= frames - 2)
    {
        vm.track_mut().optimized_events += 1;
        vm.batch();
    }
    if let Some(reader) = reader {
        let track = vm.track_mut();
        reuse.commit(&mut track.reuse, track.record.events.len(), &reader.nodes);
    }
    Ok((channels, pcm))
}
fn isolate<H: Sampling>(
    vm: &mut H,
    wave: &Callback<H>,
    at: usize,
    seek: bool,
    run: impl FnOnce(&mut H) -> Result<Output>,
) -> Result<Output> {
    let track = vm.track_mut();
    let readers = std::mem::take(&mut track.readers);
    let next_id = track.next_id;
    let sampling = std::mem::replace(&mut track.sampling, true);
    // Independent readers do not consume the event's random stream.
    // The outer PCM read has already selected the event stream. Preserve
    // isolation of mutable waveform captures without advancing the seed twice.
    let stream = (!seek).then(|| {
        if sampling {
            0
        } else {
            (track.events.len() as u64 + 1).wrapping_mul(0xd1b54a32d192ed03)
        }
    });
    // An absolute-time reader needs a distinct global time per sample.
    let numeric = vm.options().numeric;
    if vm.absolute() {
        vm.options_mut().numeric = false;
    }
    let result = vm.isolated(wave, at, stream, run);
    vm.options_mut().numeric = numeric;
    let track = vm.track_mut();
    track.sampling = sampling;
    track.next_id = next_id;
    track.readers = readers;
    result
}
pub fn mix_audio<H: Sampling>(vm: &mut H) -> Result<()> {
    if vm.options().svg_only && !vm.options().steps {
        return Ok(());
    }
    // The mixer only uses committed event PCM.
    vm.track_mut().reuse = Default::default();
    let events = std::mem::take(&mut vm.track_mut().events);
    let window = vm.track().first_frame..audio_end(vm);
    let tracks = std::mem::take(&mut vm.options_mut().tracks);
    let clip = std::mem::take(&mut vm.options_mut().clip);
    let result = super::mix::render(vm, &events, window, &tracks, &clip);
    vm.options_mut().clip = clip;
    vm.options_mut().tracks = tracks;
    vm.track_mut().events = events;
    if let Some(mix) = result? {
        vm.track_mut().peak_position = mix.peak_position;
        vm.track_mut().peak = mix.peak;
        vm.track_mut().clipped_frames = mix.clipped_frames;
        vm.track_mut().pcm = mix.pcm;
    }
    Ok(())
}
fn seekable<H: Sampling>(wave: &Callback<H>) -> bool {
    let mut pending = vec![wave.clone()];
    let mut seen = HashSet::new();
    while let Some(v) = pending.pop() {
        if v.identity().is_some_and(|id| !seen.insert(id)) {
            continue;
        }
        match v {
            Value::Native(name) if name == "noise" || crate::binding::deterministic_math(&name) => {
            }
            Value::Wave(w) if !w.sequential => {
                pending.extend(w.args.iter().filter(|v| v.callable()).cloned());
            }
            Value::Function(f) if H::inspect(&f, &mut pending) => {}
            _ => return false,
        }
    }
    true
}
