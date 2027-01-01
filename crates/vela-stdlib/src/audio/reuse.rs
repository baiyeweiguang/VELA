//! Per-compilation reuse of native waveforms sampled from local frame zero.
//! Complete events already own rounded PCM. Interior results must stay f64
//! until the last operation and can have a different channel count.
use super::{
    graph::{Node, Step},
    {Argument, Frame, Op},
};
use super::{
    mix::AudioEvent,
    wave::{Input, Value, Wave},
};
use indexmap::IndexMap;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::rc::Rc;

pub type Key = [u8; 32];
const MAX_BYTES: usize = 2 << 20;
// A single longer source may use more, up to MAX_BYTES. This target
// controls how many unproven buffers can coexist.
const PROBATION_BYTES: usize = 512 << 10;
const MIN_CAPTURE: usize = 128;

pub struct Buffer {
    channels: usize,
    samples: Vec<f64>,
}

impl Buffer {
    #[inline]
    pub fn frame(&self, n: usize) -> Frame {
        let i = n * self.channels;
        [self.samples[i], self.samples[i + self.channels - 1]]
    }

    fn bytes(&self) -> usize {
        self.samples.len() * size_of::<f64>()
    }
}

#[derive(Default, Serialize)]
pub struct Stats {
    pub events: usize,
    pub complete_hits: usize,
    pub subgraph_hits: usize,
    pub reused_frames: usize,
    pub peak_buffer_bytes: usize,
}

#[derive(Default)]
pub struct Cache {
    // At most one small index per event. PCM remains owned by AudioEvent.
    complete: HashMap<Key, usize>,
    cold: IndexMap<Key, Rc<Buffer>>,
    hot: IndexMap<Key, Rc<Buffer>>,
    bytes: usize,
    cold_bytes: usize,
}

impl Cache {
    // Promote only proven hits. A run of unique sounds should not displace a
    // frequently reused source, or fill the entire cache with speculation.
    fn replay(&mut self, key: &Key, frames: usize) -> Option<Rc<Buffer>> {
        let entry = self.hot.get(key).or_else(|| self.cold.get(key))?;
        if entry.samples.len() < frames * entry.channels {
            return None;
        }
        let entry = self.hot.shift_remove(key).unwrap_or_else(|| {
            let entry = self.cold.shift_remove(key).unwrap();
            self.cold_bytes -= entry.bytes();
            entry
        });
        self.hot.insert(*key, entry.clone());
        Some(entry)
    }

    fn reserve(&mut self, key: Key, frames: usize, channels: usize) -> bool {
        let bytes = frames.saturating_mul(channels * size_of::<f64>());
        if frames < MIN_CAPTURE || bytes > MAX_BYTES {
            return false;
        }
        // A longer request replaces an insufficient prefix only after the
        // caller has chosen to capture this source again.
        if let Some(old) = self.cold.shift_remove(&key) {
            self.cold_bytes -= old.bytes();
            self.bytes -= old.bytes();
        }
        if let Some(old) = self.hot.shift_remove(&key) {
            self.bytes -= old.bytes();
        }
        while !self.cold.is_empty()
            && (self.cold_bytes + bytes > PROBATION_BYTES || self.bytes + bytes > MAX_BYTES)
        {
            let (_, old) = self.cold.shift_remove_index(0).unwrap();
            self.cold_bytes -= old.bytes();
            self.bytes -= old.bytes();
        }
        while self.bytes + bytes > MAX_BYTES {
            // Buffers still referenced by this event's schedule are pinned.
            let Some((_, oldest)) = self.hot.first() else {
                return false;
            };
            if Rc::strong_count(oldest) != 1 {
                return false;
            }
            let (_, old) = self.hot.shift_remove_index(0).unwrap();
            self.bytes -= old.bytes();
        }
        self.cold_bytes += bytes;
        self.bytes += bytes;
        true
    }
}

#[derive(Default)]
pub struct Recipe {
    key: Option<Key>,
    shared: bool,
    channels: usize,
}

impl Recipe {
    // Reader construction visits children first. No recursive graph walks,
    // even for very deep or heavily shared DAGs. Rate is fixed within a VM.
    pub fn new<V: Value>(wave: &Rc<Wave<V>>, args: &[Argument], inputs: &[Self]) -> Self {
        let key = wave.recipe.get_or_init(|| {
            let mut hash = Sha256::new();
            hash.update(wave.op.as_bytes());
            hash.update([0, wave.channels as u8]);
            if wave.data.is_some() {
                hash.update(wave.fingerprint());
            }
            for arg in &wave.args {
                match arg.input() {
                    Input::Num(x) => {
                        hash.update([0]);
                        hash.update(x.to_le_bytes());
                    }
                    Input::Wave(child) => {
                        hash.update([1]);
                        hash.update(child.recipe.get().copied().flatten()?);
                    }
                    // Never omit calls or freeze captures, even in a parent.
                    _ => return None,
                }
            }
            Some(hash.finalize().into())
        });
        // A pure graph has a fixed width. Keep only one f64 for mono.
        let stereo = wave.channels == 2
            || matches!(wave.op, "pan" | "stereo")
            || args
                .iter()
                .any(|arg| matches!(arg, Argument::Source(i) if inputs[*i].channels == 2));
        Self {
            key: *key,
            shared: Rc::strong_count(wave) > 1,
            channels: if stereo { 2 } else { 1 },
        }
    }
}

#[derive(Default)]
pub struct Plan {
    root: Option<Key>,
    capture: Option<(Key, usize, Buffer)>,
}

impl Plan {
    pub fn prepare<V, P>(
        &mut self,
        cache: &mut Cache,
        stats: &mut Stats,
        events: &[AudioEvent],
        nodes: &mut Vec<Node<V, P>>,
        recipes: Vec<Recipe>,
        frames: usize,
    ) -> Option<usize> {
        stats.events += 1;
        let root = nodes.len() - 1;
        self.root = recipes[root].key;
        if let Some(&index) = self.root.as_ref().and_then(|key| cache.complete.get(key)) {
            if events[index].frames >= frames {
                stats.complete_hits += 1;
                stats.reused_frames += frames;
                return Some(index);
            }
        }

        // Walk back from the output. A cached parent cuts only its own
        // edges: another live consumer may still need a shared child.
        if root == 0 && cache.hot.is_empty() && cache.cold.is_empty() {
            return None;
        }
        let mut live = vec![false; nodes.len()];
        live[root] = true;
        let mut candidate = None;
        let mut priority = 0;
        let mut pruned = false;
        for i in (0..=root).rev() {
            if !live[i] {
                continue;
            }
            let node = &mut nodes[i];
            if let Some(key) = recipes[i].key {
                if let Some(buffer) = cache.replay(&key, frames) {
                    node.channels = buffer.channels;
                    node.op = Step::Replay(buffer);
                    node.args.clear();
                    stats.subgraph_hits += 1;
                    stats.reused_frames += frames;
                    pruned = true;
                    continue;
                }
                // Prefer a shared input to its one-off effect. Reference counts
                // are a cost hint only. Equivalence always uses the full key.
                if i != root {
                    let score = match node.op {
                        Step::Dsp(Op::Envelope(..)) => 0,
                        Step::Dsp(Op::Gain | Op::Pan | Op::Fade) => usize::from(recipes[i].shared),
                        _ if recipes[i].shared => 3,
                        _ if node.args.iter().any(|a| matches!(a, Argument::Source(_))) => 2,
                        _ => 0,
                    };
                    if score > priority {
                        priority = score;
                        candidate = Some((key, i));
                    }
                }
            }
            for arg in &node.args {
                if let Argument::Source(j) = arg {
                    live[*j] = true;
                }
            }
        }
        // Use the existing f64 slots to capture at most one interior signal.
        // When the expensive source already hit, avoid retaining a different
        // downstream effect for every placement.
        if let Some((key, slot)) = candidate.filter(|(k, i)| {
            (!pruned || priority == 3) && cache.reserve(*k, frames, recipes[*i].channels)
        }) {
            let channels = recipes[slot].channels;
            self.capture = Some((
                key,
                slot,
                Buffer {
                    channels,
                    samples: Vec::with_capacity(frames * channels),
                },
            ));
            stats.peak_buffer_bytes = stats.peak_buffer_bytes.max(cache.bytes);
        }
        if pruned {
            self.compact(nodes, &live);
        }
        None
    }

    fn compact<V, P>(&mut self, nodes: &mut Vec<Node<V, P>>, live: &[bool]) {
        let mut remap = vec![0; nodes.len()];
        let mut pos = 0;
        for i in 0..nodes.len() {
            if live[i] {
                for arg in &mut nodes[i].args {
                    if let Argument::Source(slot) = arg {
                        *slot = remap[*slot];
                    }
                }
                remap[i] = pos;
                nodes.swap(pos, i);
                pos += 1;
            }
        }
        nodes.truncate(pos);
        if let Some((_, slot, _)) = &mut self.capture {
            *slot = remap[*slot];
        }
    }

    #[inline]
    pub fn record(&mut self, slots: &[Frame]) {
        if let Some((_, slot, buffer)) = &mut self.capture {
            let [left, right] = slots[*slot];
            buffer.samples.push(left);
            if buffer.channels == 2 {
                buffer.samples.push(right);
            }
        }
    }

    pub fn commit<V, P>(self, cache: &mut Cache, index: usize, nodes: &[Node<V, P>]) {
        if let Some(key) = self.root {
            cache.complete.insert(key, index);
        }
        if let Some((key, slot, buffer)) = self.capture {
            debug_assert_eq!(nodes[slot].channels, buffer.channels);
            cache.cold.insert(key, Rc::new(buffer));
        }
    }
}
