//! Schedule events on one global integer grid. Audio callback time remains
//! local to each event, even for absolute time marks and delayed starts.
use super::{graph, reuse, AudioEvent};
use crate::{syntax::Field, Env, Error, Result, Value, Vm};
use num_bigint::BigInt;
use num_traits::ToPrimitive;

pub fn frame_at(seconds: f64, rate: usize) -> usize {
    // Multiplying .175 by 44100 directly in binary64 can round just below
    // the half-sample boundary. Preserve the authored decimal through scaling.
    let time = crate::svg::seconds(seconds) * BigInt::from(rate);
    (time.to_f64().unwrap_or(f64::INFINITY) + 0.5).floor() as usize
}

fn parse_time(v: &Value) -> Option<f64> {
    match v {
        Value::Num(x) => Some(*x),
        Value::Str(text) => {
            let text = text.trim();
            if let Some(ms) = text.strip_suffix("ms") {
                Some(ms.parse::<f64>().ok()? / 1000.)
            } else {
                text.strip_suffix('s').unwrap_or(text).parse().ok()
            }
        }
        _ => None,
    }
}

fn frame(vm: &mut Vm, v: &Value, at: usize, begin: bool, inherited: bool) -> Result<usize> {
    let rate = vm.options.sample_rate;
    if let Value::Str(s) = v {
        vm.charge(at, 1 + s.chars().count() / 64, 0)?;
    }
    if let Some(t) = parse_time(v).filter(|&t| t.is_finite() && t >= 0.) {
        let frames = frame_at(t, rate);
        if frames > 0 || begin {
            return Ok(frames);
        }
    }
    let mut e = if inherited {
        Error::new(
            at,
            "E_AUDIO_TIMING",
            "Cannot inherit begin from !timeline. Specify begin on !sound",
        )
    } else {
        Error::new(
            at,
            "E_AUDIO_TIME",
            if begin {
                "begin must be a nonnegative time"
            } else {
                "Audio duration must span at least one sample frame"
            },
        )
    };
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

fn track_id(vm: &mut Vm, v: &Value, at: usize) -> Result<usize> {
    let n = if let Value::Str(s) = v {
        vm.charge(at, 1 + s.chars().count() / 64, 0)?;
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

fn marks(vm: &mut Vm, ts: &[Value], at: usize) -> Result<(f64, f64)> {
    let invalid = |msg: &str| Error::new(at, "E_AUDIO_TIME", msg);
    if !(2..=2049).contains(&ts.len()) {
        return Err(invalid("Time marks must be an array of 2 to 2049 entries"));
    }
    vm.capacity(ts.len(), at, ts.len())?;
    let mut last = 0.;
    for (i, v) in ts.iter().enumerate() {
        last=v.as_num().filter(|&x|x.is_finite()&&x>=last)
            .ok_or_else(||invalid(&format!("Time mark {} must be a finite nonnegative time in seconds. Times must be nondecreasing",i+1)))?;
    }
    let first = ts[0].as_num().unwrap();
    if first == last {
        return Err(invalid("The last time mark must be greater than the first"));
    }
    Ok((first, last))
}

fn parameters(
    vm: &mut Vm,
    fields: &[Field],
    env: &Env,
    at: usize,
) -> Result<(usize, usize, usize, Value)> {
    let mut positional = Vec::new();
    let mut begin = None;
    for (key, v, pos) in vm.fields(fields, env)? {
        match key.as_deref() {
            None => positional.push((v, pos)),
            Some("begin") => begin = Some((v, pos)),
            Some(k) => {
                let mut err = Error::new(
                    pos,
                    "E_SOUND_SYNTAX",
                    "begin is the only named argument accepted by !sound",
                );
                err.details.insert("parameter".into(), k.into());
                return Err(err);
            }
        }
    }
    if !(2..=3).contains(&positional.len()) {
        return Err(Error::new(
            at,
            "E_SOUND_SYNTAX",
            "Expected !sound [track] duration waveform",
        ));
    }
    let (wave, wave_at) = positional.pop().unwrap();
    let (duration, pos) = positional.pop().unwrap();
    let track = if let Some((v, p)) = positional.pop() {
        track_id(vm, &v, p)?
    } else {
        0
    };
    let mut end = None;
    if let Value::Array(ts) = &duration {
        let (a, b) = marks(vm, &ts.borrow(), pos).map_err(|mut err| {
            err.details.insert("parameter".into(), "duration".into());
            err.details
                .insert("sample_rate".into(), vm.options.sample_rate.into());
            err
        })?;
        if let Some((_, p)) = begin {
            return Err(Error::new(
                p,
                "E_AUDIO_TIMING",
                "Audio time marks cannot be combined with begin",
            ));
        }
        begin = Some((Value::Num(a), pos));
        end = Some(b);
    }
    let mut start = if let Some((v, p)) = &begin {
        frame(vm, v, *p, true, false)?
    } else {
        0
    };
    if let Some(clock) = &vm.clock {
        for (k, v) in clock.defaults.clone() {
            if k == "begin" && begin.is_none() {
                start = frame(vm, &Value::Str(v.clone()), at, true, true)?;
            }
            if matches!(k.as_str(), "repeatDur" | "end")
                || k == "repeatCount" && parse_time(&Value::Str(v)) != Some(1.)
            {
                let mut e = Error::new(
                    at,
                    "E_AUDIO_TIMING",
                    "Audio cannot inherit repeat or end conditions. Use a loop to schedule sounds",
                );
                e.details.insert("parameter".into(), k.into());
                return Err(e);
            }
        }
    }
    if !crate::builtins::callable(&wave) {
        return Err(Error::new(
            wave_at,
            "E_AUDIO_SAMPLE",
            "The final positional argument to !sound must be a waveform function",
        ));
    }
    let frames = if let Some(b) = end {
        let stop = frame(vm, &Value::Num(b), pos, false, false)?;
        if stop <= start {
            let mut err = Error::new(
                pos,
                "E_AUDIO_TIME",
                "Audio time marks must span at least one sample frame",
            );
            err.details.insert("parameter".into(), "duration".into());
            err.details
                .insert("sample_rate".into(), vm.options.sample_rate.into());
            return Err(err);
        }
        stop - start
    } else {
        frame(vm, &duration, pos, false, false)?
    };
    Ok((track, start, frames, wave))
}

impl Vm {
    pub fn sound(&mut self, fields: &[Field], env: &Env, at: usize) -> Result<()> {
        let index = self.audio.events.len();
        let mut track_id = None;
        let result = (|| {
            let (track, start, frames, wave) = parameters(self, fields, env, at)?;
            track_id = Some(track);
            if index >= self.limits.audio_events {
                return Err(self.exceeded(at, "audio_events", index + 1));
            }
            let stop = start.saturating_add(frames);
            if stop > self.limits.audio_frames {
                return Err(self.exceeded(at, "audio_frames", stop));
            }
            let visual = self.options.svg_only && !self.options.steps;
            let skip = visual && self.audio.analysis.can_skip(self.file, at, &wave);
            let count = self.audio.sample_calls.saturating_add(frames);
            if !skip && count > self.limits.audio_samples {
                return Err(self.exceeded(at, "audio_samples", count));
            }
            let metadata = 192 + 8 * self.stack.len();
            self.charge(
                at,
                1,
                metadata.saturating_add(if skip { 0 } else { frames.saturating_mul(8) }),
            )?;
            let (channels, pcm) = if skip {
                (None, vec![])
            } else {
                self.audio.sample_calls = count;
                let previous = std::mem::take(&mut self.audio.readers);
                let result = crate::incremental::pcm(self, &wave, frames, visual, |vm| {
                    event_samples(vm, wave.clone(), at, start, frames, visual)
                });
                self.audio.readers = previous;
                let (channels, pcm) = result?;
                (Some(channels), pcm)
            };
            self.audio.events.push(AudioEvent {
                at,
                index,
                file: self.file,
                track,
                start,
                frames,
                channels,
                pcm,
                calls: self.stack.clone(),
                call_files: self.call_files.clone(),
            });
            self.event("sound", "!sound", at);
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
}

pub(super) struct Repeated {
    index: usize,
    steps: usize,
    bytes: usize,
}

/// Refer to an already committed event, so the cache never owns a second
/// copy of a waveform or any lexical state. The mixed track, absolute offset
/// and event context are independent of local waveform sampling.
fn event_samples(
    vm: &mut Vm,
    wave: Value,
    at: usize,
    start: usize,
    frames: usize,
    visual: bool,
) -> Result<(usize, Vec<f32>)> {
    let key = if visual {
        None
    } else {
        vm.wave_key(&wave, frames)
    };
    if let Some(hit) = key.as_ref().and_then(|key| vm.audio.repeated.get(key)) {
        if hit.steps <= vm.limits.steps.saturating_sub(vm.steps)
            && hit.bytes <= vm.limits.allocation.saturating_sub(vm.allocated)
        {
            let (index, steps, bytes) = (hit.index, hit.steps, hit.bytes);
            vm.charge(at, steps, bytes)?;
            vm.audio.cache_hits += 1;
            vm.audio.optimized_events += usize::from(vm.options.numeric);
            let event = &vm.audio.events[index];
            return Ok((event.channels.unwrap(), event.pcm.clone()));
        }
    }
    let before = (vm.steps, vm.allocated);
    let result = sample_event(vm, wave, at, start, frames, visual)?;
    if let Some(key) = key.filter(|_| vm.audio.repeated.len() < 1024) {
        vm.audio.repeated.insert(
            key,
            Repeated {
                index: vm.audio.events.len(),
                steps: vm.steps - before.0,
                bytes: vm.allocated - before.1,
            },
        );
    }
    Ok(result)
}

fn sample_event(
    vm: &mut Vm,
    wave: Value,
    at: usize,
    start: usize,
    frames: usize,
    visual: bool,
) -> Result<(usize, Vec<f32>)> {
    let mut reuse = reuse::Plan::default();
    let mut reader = match &wave {
        Value::Wave(w) if w.spectrum.is_none() => {
            // A very short event costs less to render than to fingerprint.
            let enabled = !visual && vm.options.numeric && vm.cancel.is_none() && frames >= 32;
            let mut recipes = Vec::new();
            let mut plan = graph::Reader::new(vm, w, at, enabled.then_some(&mut recipes))?;
            plan.prepare_event(vm, frames, at)?;
            vm.audio.optimized_events += usize::from(vm.options.numeric);
            // Charge and validate the original schedule, even for a complete hit.
            if enabled {
                if let Some(index) = reuse.prepare(&mut vm.audio, &mut plan.nodes, recipes, frames)
                {
                    let event = &vm.audio.events[index];
                    let channels = event.channels.unwrap();
                    return Ok((channels, event.pcm[..frames * channels].to_vec()));
                }
            }
            Some(plan)
        }
        _ => None,
    };
    let rate = vm.options.sample_rate as f64;
    let mut scalar = if reader.is_none() && frames >= 8 {
        crate::exec::SamplePlan::new(vm, &wave)
    } else {
        None
    };
    if let Some(plan) = &scalar {
        vm.charge(at, 0, plan.storage())?;
    }
    let start_calls = vm.numeric_engine.hits(&wave);
    let mut channels = 0;
    let mut pcm = Vec::new();
    for n in 0..frames {
        if n % 256 == 0 && vm.cancel.is_some() {
            vm.charge(at, 0, 0)?;
        }
        let t = n as f64 / rate;
        let sample = (|| {
            let (values, count) = if let Some(r) = reader.as_mut() {
                let sample = r.tick(vm, t, n, at)?;
                reuse.record(&r.slots);
                sample
            } else {
                let v = if let Some(plan) = &mut scalar {
                    plan.sample(vm, &wave, t, n, at)?
                } else {
                    vm.call(wave.clone(), vec![Value::Num(t), Value::Num(n as f64)], at)?
                };
                graph::sample(&v, at, channels)?
            };
            if n == 0 && !visual {
                pcm.reserve_exact(frames * count);
            }
            channels = count;
            for (c, &x) in values[..count].iter().enumerate() {
                let rounded = x as f32;
                if !rounded.is_finite() {
                    let mut e = Error::new(
                        at,
                        "E_AUDIO_SAMPLE",
                        "Audio samples must be finite numbers representable as float32",
                    );
                    e.details.insert("channel".into(), c.into());
                    return Err(e);
                }
                if !visual {
                    pcm.push(rounded);
                }
            }
            Ok(())
        })();
        sample.map_err(|mut e: Error| {
            e.details.insert("sample_index".into(), n.into());
            e.details.insert("sample_time".into(), t.into());
            e.details.insert("global_frame".into(), (start + n).into());
            e
        })?;
    }
    if reader.is_none()
        && frames > 2
        && (scalar.is_some_and(|plan| plan.accelerated())
            || vm.numeric_engine.hits(&wave).saturating_sub(start_calls) >= frames - 2)
    {
        vm.audio.optimized_events += 1;
        vm.numeric_engine.batch();
    }
    if let Some(reader) = reader {
        reuse.commit(&mut vm.audio, &reader.nodes);
    }
    Ok((channels, pcm))
}
