//! Float32 source samples are summed in commit order, in bounded f64 blocks.
//! Track selection only changes the mix, never callback execution or duration.
use super::AudioEvent;
use crate::{Error, Result, Vm};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const BLOCK: usize = 4096;

fn context(mut e: Error, event: &AudioEvent) -> Error {
    e.stack.clone_from(&event.calls);
    e.call_files.clone_from(&event.call_files);
    e.file = Some(event.file);
    e.details.insert("event_index".into(), event.index.into());
    e.details.insert("track".into(), event.track.into());
    e
}

fn charge(vm: &mut Vm, event: &AudioEvent, steps: usize, bytes: usize) -> Result<()> {
    vm.charge(event.at, steps, bytes)
        .map_err(|e| context(e, event))
}

// Include each overlapping slice and its offset in commit order. Moving a
// declaration or changing its selected samples invalidates only affected blocks.
fn mix_key(events: &[&AudioEvent], first: usize, end: usize) -> [u8; 32] {
    let mut key = Sha256::new();
    key.update((end - first).to_le_bytes());
    for e in events {
        let from = first.max(e.start);
        let until = end.min(e.start + e.frames);
        let channels = e.channels.unwrap();
        key.update((from - first).to_le_bytes());
        key.update((until - first).to_le_bytes());
        key.update([channels as u8]);
        for value in &e.pcm[(from - e.start) * channels..(until - e.start) * channels] {
            key.update(value.to_le_bytes());
        }
    }
    key.finalize().into()
}

fn render(vm: &mut Vm, events: &[AudioEvent]) -> Result<()> {
    let Some(last) = events.iter().max_by_key(|e| e.start + e.frames) else {
        return Ok(());
    };
    let frames = last.start + last.frames;
    charge(vm, last, frames, frames.saturating_mul(16))?;
    let mut blocks: BTreeMap<usize, Vec<&AudioEvent>> = BTreeMap::new();
    for e in events {
        if !vm.options.tracks.is_empty() && !vm.options.tracks.contains(&e.track) {
            continue;
        }
        let first = e.start / BLOCK;
        let end = (e.start + e.frames - 1) / BLOCK + 1;
        charge(vm, e, 0, (end - first) * 8)?;
        for i in first..end {
            blocks.entry(i).or_default().push(e);
        }
    }
    let mut output = vec![0; frames * 8];
    let mut peak = 0.;
    let mut position = 0;
    let mut clipped = 0;
    for (&i, active) in &blocks {
        let first = i * BLOCK;
        let end = (first + BLOCK).min(frames);
        charge(vm, active[0], 0, 128 + (end - first) * 24)?;
        let cache = crate::incremental::enabled(vm);
        let key = cache.then(|| mix_key(active, first, end));
        // Store f64 sums, before clipping and rounding. This preserves exact
        // peak diagnostics when clip mode or neighboring events change.
        let bytes = key
            .as_ref()
            .and_then(|key| crate::incremental::product_get(vm, "mix", key))
            .filter(|data| data.len() == (end - first) * 16);
        let mut mixed = vec![[0f64; 2]; end - first];
        for &e in active {
            let start = first.max(e.start);
            let stop = end.min(e.start + e.frames);
            charge(vm, e, stop - start, 0)?;
            if bytes.is_some() {
                continue;
            }
            let channels = e.channels.unwrap();
            for idx in start..stop {
                let offset = (idx - e.start) * channels;
                let out = &mut mixed[idx - first];
                out[0] += e.pcm[offset] as f64;
                out[1] += e.pcm[offset + channels - 1] as f64;
            }
        }
        if let Some(data) = bytes {
            for (x, b) in mixed.iter_mut().flatten().zip(data.chunks_exact(8)) {
                *x = f64::from_le_bytes(b.try_into().unwrap());
            }
        } else if let Some(key) = key {
            let data = mixed
                .iter()
                .flatten()
                .flat_map(|x| x.to_le_bytes())
                .collect();
            crate::incremental::product_put(vm, "mix", &key, data);
        }
        for (k, pair) in mixed.into_iter().enumerate() {
            if vm.options.clip == "hard" && pair.iter().any(|x| x.abs() > 1.) {
                clipped += 1;
            }
            for (c, x) in pair.into_iter().enumerate() {
                let offset = (first + k) * 2 + c;
                if x.abs() > peak {
                    peak = x.abs();
                    position = offset;
                }
                output[offset * 4..offset * 4 + 4]
                    .copy_from_slice(&(x.clamp(-1., 1.) as f32).to_le_bytes());
            }
        }
    }
    if peak > 1. && vm.options.clip == "error" {
        let frame = position / 2;
        let channel = position % 2;
        let related = blocks[&(frame / BLOCK)]
            .iter()
            .copied()
            .filter(|e| {
                if !(e.start..e.start + e.frames).contains(&frame) {
                    return false;
                }
                let channels = e.channels.unwrap();
                e.pcm[(frame - e.start) * channels + channel % channels] != 0.
            })
            .collect::<Vec<_>>();
        let last = related.last().unwrap();
        let mut e = context(
            Error::new(
                last.at,
                "E_AUDIO_CLIP",
                "Mix exceeds [-1,1]. Reduce the amplitude or select clip=hard",
            ),
            last,
        );
        e.details.insert("peak".into(), peak.into());
        e.details.insert("global_frame".into(), frame.into());
        e.details.insert("channel".into(), channel.into());
        e.details
            .insert("sample_index".into(), (frame - last.start).into());
        e.details.insert(
            "sample_time".into(),
            ((frame - last.start) as f64 / vm.options.sample_rate as f64).into(),
        );
        e.details.insert(
            "related_events".into(),
            json!(related[related.len().saturating_sub(12)..]
                .iter()
                .map(|e| e.index)
                .collect::<Vec<_>>()),
        );
        return Err(e);
    }
    vm.audio.peak_position = position;
    vm.audio.peak = peak;
    vm.audio.clipped_frames = clipped;
    vm.audio.pcm = output;
    Ok(())
}

impl Vm {
    pub fn mix_audio(&mut self) -> Result<()> {
        if self.options.svg_only && !self.options.steps {
            return Ok(());
        }
        // The mixer only uses committed event PCM.
        self.audio.reuse = Default::default();
        let events = std::mem::take(&mut self.audio.events);
        let result = render(self, &events);
        self.audio.events = events;
        result
    }
}
