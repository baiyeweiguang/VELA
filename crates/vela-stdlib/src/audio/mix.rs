//! Float32 source samples are summed in commit order, in bounded f64 blocks.
//! Track selection only changes the mix, never callback execution or duration.
pub use super::AudioEvent;
use crate::host::Resources;
use crate::{Error, Result};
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

fn charge(vm: &mut impl Resources, event: &AudioEvent, steps: usize, bytes: usize) -> Result<()> {
    vm.budget()
        .charge(event.at, steps, bytes)
        .map_err(|e| context(e, event))
}

// Include each overlapping slice and its offset in commit order. Moving a
// declaration or changing its selected samples invalidates only affected blocks.
fn mix_key(events: &[&AudioEvent], first: usize, end: usize) -> [u8; 32] {
    let mut key = Sha256::new();
    key.update((end - first).to_le_bytes());
    for e in events {
        let from = first.max(e.pcm_start);
        let until = end.min(e.pcm_end());
        let channels = e.channels.unwrap();
        key.update((from - first).to_le_bytes());
        key.update((until - first).to_le_bytes());
        key.update([channels as u8]);
        for value in &e.pcm[(from - e.pcm_start) * channels..(until - e.pcm_start) * channels] {
            key.update(value.to_le_bytes());
        }
    }
    key.finalize().into()
}

// One contiguous mix per event. LLVM can widen the adjacent independent
// samples to packed binary64 lanes. Keep events in their original order,
// including for clipping diagnostics and cancellation accounting.
fn accumulate(out: &mut [[f64; 2]], pcm: &[f32], channels: usize) {
    debug_assert_eq!(out.len() * channels, pcm.len());
    if channels == 1 {
        for (frame, &sample) in out.iter_mut().zip(pcm) {
            let v = f64::from(sample);
            frame[0] += v;
            frame[1] += v;
        }
    } else {
        debug_assert_eq!(channels, 2);
        for (value, &sample) in out.as_flattened_mut().iter_mut().zip(pcm) {
            *value += f64::from(sample);
        }
    }
}

pub struct Mix {
    pub pcm: Vec<u8>,
    pub peak: f64,
    pub peak_position: usize,
    pub clipped_frames: usize,
}

pub fn render(
    vm: &mut impl Resources,
    events: &[AudioEvent],
    window: std::ops::Range<usize>,
    tracks: &[usize],
    clip: &str,
) -> Result<Option<Mix>> {
    let Some(last) = events.iter().max_by_key(|e| e.start + e.frames) else {
        return Ok(None);
    };
    let origin = window.start;
    let last_frame = (last.start + last.frames).min(window.end);
    let frames = last_frame.saturating_sub(origin);
    charge(vm, last, frames, frames.saturating_mul(16))?;
    let mut blocks: BTreeMap<usize, Vec<&AudioEvent>> = BTreeMap::new();
    for e in events {
        if !tracks.is_empty() && !tracks.contains(&e.track) {
            continue;
        }
        // A computed !duration can follow the SVG. Intersect the stored
        // segment with the final schedule before constructing any blocks.
        let begin = e.pcm_start.max(origin);
        let stop = e.pcm_end().min(last_frame);
        if stop <= begin {
            continue;
        }
        let first = begin / BLOCK;
        let end = stop.div_ceil(BLOCK);
        charge(vm, e, 0, (end - first) * 8)?;
        for i in first..end {
            blocks.entry(i).or_default().push(e);
        }
    }
    let mut output = vec![0; frames * 8];
    let mut peak = 0.;
    let mut position = origin * 2;
    let mut clipped = 0;
    for (&i, active) in &blocks {
        let first = (i * BLOCK).max(origin);
        let end = ((i + 1) * BLOCK).min(last_frame);
        charge(vm, active[0], 0, 128 + (end - first) * 24)?;
        let cache = vm.cached();
        let key = cache.then(|| mix_key(active, first, end));
        // Store f64 sums, before clipping and rounding. This preserves exact
        // peak diagnostics when clip mode or neighboring events change.
        let bytes = key
            .as_ref()
            .and_then(|key| vm.product_get("mix", key))
            .filter(|data| data.len() == (end - first) * 16);
        let mut mixed = vec![[0f64; 2]; end - first];
        for &e in active {
            let start = first.max(e.pcm_start);
            let stop = end.min(e.pcm_end());
            charge(vm, e, stop - start, 0)?;
            if bytes.is_some() {
                continue;
            }
            let channels = e.channels.unwrap();
            let samples = &e.pcm[(start - e.pcm_start) * channels..(stop - e.pcm_start) * channels];
            accumulate(&mut mixed[start - first..stop - first], samples, channels);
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
            vm.product_put("mix", &key, data);
        }
        for (k, pair) in mixed.into_iter().enumerate() {
            if clip == "hard" && pair.iter().any(|x| x.abs() > 1.) {
                clipped += 1;
            }
            for (c, x) in pair.into_iter().enumerate() {
                let offset = (first + k) * 2 + c;
                if x.abs() > peak {
                    peak = x.abs();
                    position = offset;
                }
                let byte = (offset - origin * 2) * 4;
                output[byte..byte + 4].copy_from_slice(&(x.clamp(-1., 1.) as f32).to_le_bytes());
            }
        }
    }
    if peak > 1. && clip == "error" {
        let frame = position / 2;
        let channel = position % 2;
        let related = blocks[&(frame / BLOCK)]
            .iter()
            .copied()
            .filter(|e| e.contributes(frame, channel))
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
            ((frame - last.start) as f64 / vm.options().sample_rate as f64).into(),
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
    Ok(Some(Mix {
        peak,
        peak_position: position,
        clipped_frames: clipped,
        pcm: output,
    }))
}

#[cfg(test)]
#[test]
fn packed_mix_matches_commit_order_at_unaligned_edges() {
    let mut actual = vec![[0.; 2]; BLOCK + 3];
    let mut expected = actual.clone();
    for (offset, n, channels, scale) in [
        (1, BLOCK, 2, 1e20_f32),
        (0, BLOCK + 1, 1, 1.),
        (1, BLOCK, 2, -1e20),
        (3, BLOCK, 2, -0.125),
        (7, 1, 1, -0.),
    ] {
        let pcm = (0..n * channels)
            .map(|i| (i as f32 - 17.) * scale)
            .collect::<Vec<_>>();
        accumulate(&mut actual[offset..offset + n], &pcm, channels);
        for i in 0..n {
            expected[i + offset][0] += pcm[i * channels] as f64;
            expected[i + offset][1] += pcm[(i + 1) * channels - 1] as f64;
        }
        for (&a, &b) in actual.iter().zip(&expected) {
            assert_eq!(a.map(f64::to_bits), b.map(f64::to_bits));
        }
    }
}
