//! Bounded, per-engine immutable port products. A lookup fingerprint is a
//! candidate only. A hit additionally checks every observed input by bits.
use super::eval::MapMemo;
use super::*;
use crate::scene::Geometry;
use specialize::Feedback;
use std::{
    collections::{hash_map, HashMap, VecDeque},
    sync::{Arc, Mutex},
};

pub(super) type Inputs = [Value; 128];
pub(super) use crate::scene::columns::ROWS as BATCH;
const FEEDBACK_WEIGHT: usize = 4;

pub(super) struct Retention {
    pub weight: Option<usize>,
    pub individual: bool,
}

pub(super) struct Row {
    pub geometry: Arc<Geometry>,
    pub args: Coordinates,
    pub reads: Dependencies,
}
#[derive(Default)]
pub(super) struct Counters {
    pub packed_pages: u64,
    pub math_ops: u64,
    pub math_runs: u64,
    pub math_batches: u64,
    pub native_batches: u64,
    pub math_builds: u64,
    pub math_fallbacks: u64,
    pub built: u64,
    pub bytes: u64,
    pub hits: u64,
    pub paints: u64,
    pub specialized: u64,
    pub columns: u64,
    pub affected: u64,
    pub changed: u64,
    pub reused_pages: u64,
}

#[derive(Hash, Eq, PartialEq, Clone)]
pub(super) enum Key {
    Hot(Digest),
    Port(Digest, Box<[u64]>),
    Shape(u8, [u64; 4]),
    Map(Digest, Box<[u64]>, usize, i64),
    Paint(Color),
}

enum Entry {
    Hot(Arc<Feedback>),
    Memo(Dependencies, Box<[u64]>, Arc<Geometry>, Coordinates),
    Frozen(Arc<Geometry>),
    Map(Arc<MapMemo>, usize),
    Paint,
}

impl Entry {
    fn weight(&self) -> usize {
        // A column can keep its entire batch alive after eviction of the
        // individual memo records. Account for its retained geometry too.
        match self {
            Self::Map(_, weight) => *weight,
            Self::Hot(_) => FEEDBACK_WEIGHT,
            _ => 1,
        }
    }
}

#[derive(Default)]
struct Store {
    table: HashMap<Key, Entry>,
    order: VecDeque<Key>,
    size: usize,
    capacity: usize,
}
impl Store {
    fn insert(&mut self, key: Key, value: Entry) {
        let weight = value.weight();
        if weight > self.capacity {
            return;
        }
        match self.table.entry(key) {
            hash_map::Entry::Occupied(mut slot) => self.size -= slot.insert(value).weight(),
            hash_map::Entry::Vacant(slot) => {
                self.order.push_back(slot.key().clone());
                slot.insert(value);
            }
        }
        self.size += weight;
        while self.size > self.capacity {
            let oldest = self.order.pop_front().unwrap();
            self.size -= self.table.remove(&oldest).unwrap().weight();
        }
    }
}

/// Shared across revisions of an engine. Neither a path nor a memo owns its
/// source offsets. The current program supplies them even when all ports hit.
pub struct DrawCache {
    store: Mutex<Store>,
    pub(super) enabled: bool,
    math: bool,
}

pub(super) fn values(mask: Dependencies, inputs: &Inputs) -> impl Iterator<Item = u64> + '_ {
    bits(mask).map(|i| inputs[i].bits())
}

impl Default for DrawCache {
    fn default() -> Self {
        Self::new(16_384)
    }
}

impl DrawCache {
    /// Capacity in weighted entries. Zero selects the scalar reference path.
    pub fn new(capacity: usize) -> Self {
        Self {
            store: Mutex::new(Store {
                capacity,
                ..Default::default()
            }),
            enabled: capacity != 0,
            math: capacity != 0,
        }
    }

    /// Disable just the feedback kernel for independent differential tests.
    #[cfg(test)]
    pub fn with_math_specialization(mut self, enable: bool) -> Self {
        self.math = self.enabled && enable;
        self
    }
    pub(super) fn feedback(&self, port: &Port) -> Option<Arc<Feedback>> {
        if !self.math || port.deps >> INDEX == 0 {
            return None;
        }
        let key = Key::Hot(port.code);
        let mut store = self.store.lock().unwrap();
        if let Some(Entry::Hot(h)) = store.table.get(&key) {
            return Some(h.clone());
        }
        let feedback = Arc::new(Feedback::default());
        store.insert(key, Entry::Hot(feedback.clone()));
        Some(feedback)
    }
    pub(super) fn paint(&self, color: Color, counts: &mut Counters) {
        if !self.enabled {
            counts.paints += 1;
            return;
        }
        let mut store = self.store.lock().unwrap();
        let key = Key::Paint(color);
        if !store.table.contains_key(&key) {
            counts.paints += 1;
            store.insert(key, Entry::Paint);
        }
    }

    // Reserve room for all columns first. A second copy in the per-index
    // memo and content tables must not evict the start of the same scan.
    pub(super) fn retention(
        &self,
        draw: &Draw,
        indexed: bool,
        len: usize,
        style_deps: Dependencies,
    ) -> Retention {
        let port = &draw.geometry;
        let inputs =
            ((port.deps & EXTERNAL).count_ones() + (style_deps & EXTERNAL).count_ones()) as usize;
        let feedback = usize::from(self.math && port.deps & !EXTERNAL != 0) * FEEDBACK_WEIGHT;
        let paints = 1 + usize::from(draw.stroke.is_some());
        let data = len + len.div_ceil(BATCH) * (1 + inputs / 8);
        let weight = data + feedback + paints;
        let capacity = self.store.lock().unwrap().capacity;
        // A cursor-independent port needs only one shared shape and,
        // for computed coordinates, one memo for the entire loop.
        let shared = if indexed {
            0
        } else {
            1 + usize::from(!port.literal)
        };
        Retention {
            weight: (weight + shared <= capacity).then_some(data),
            individual: !indexed || weight + 2 * len <= capacity,
        }
    }

    pub(super) fn map(
        &self,
        port: &Port,
        slot: usize,
        start: i64,
        inputs: &Inputs,
    ) -> (Key, Option<Arc<MapMemo>>) {
        let outer = port.deps & !EXTERNAL & !(1u128 << slot);
        let key = Key::Map(port.code, values(outer, inputs).collect(), slot, start);
        let prior = match self.store.lock().unwrap().table.get(&key) {
            Some(Entry::Map(memo, _)) => Some(memo.clone()),
            _ => None,
        };
        (key, prior)
    }
    pub(super) fn publish(&self, key: Key, memo: MapMemo, weight: usize) {
        self.store
            .lock()
            .unwrap()
            .insert(key, Entry::Map(Arc::new(memo), weight))
    }
    pub(super) fn geometry(
        &self,
        port: &Port,
        inputs: &Inputs,
        at: usize,
        counts: &mut Counters,
        args: impl FnOnce(&mut Counters) -> Result<(Coordinates, Dependencies)>,
    ) -> Result<Row> {
        if !self.enabled {
            let (args, reads) = args(counts)?;
            return freeze(port, args, reads, at, counts);
        }
        // Outer indices discriminate neighboring iterations. Changes to
        // unused conditional inputs do not invalidate the observed trace.
        // Literal coordinates are already their own content key. Keeping a
        // second record with an empty input trace would halve capacity.
        let lookup = (!port.literal)
            .then(|| Key::Port(port.code, values(port.deps & !EXTERNAL, inputs).collect()));
        if let Some(key) = &lookup {
            let store = self.store.lock().unwrap();
            if let Some(Entry::Memo(mask, guard, geometry, args)) = store.table.get(key) {
                if values(*mask, inputs).eq(guard.iter().copied()) {
                    counts.hits += 1;
                    return Ok(Row {
                        geometry: geometry.clone(),
                        args: *args,
                        reads: *mask,
                    });
                }
            }
        }
        // Never run the interpreter with the shared store locked.
        let (args, reads) = args(counts)?;
        let content = Key::Shape(port.shape as u8, args.map(f64::to_bits));
        let mut store = self.store.lock().unwrap();
        let result = if let Some(Entry::Frozen(g)) = store.table.get(&content) {
            counts.hits += 1;
            g.clone()
        } else {
            let g = freeze(port, args, reads, at, counts)?.geometry;
            store.insert(content, Entry::Frozen(g.clone()));
            g
        };
        if let Some(key) = lookup {
            store.insert(
                key,
                Entry::Memo(reads, values(reads, inputs).collect(), result.clone(), args),
            );
        }
        Ok(Row {
            geometry: result,
            reads,
            args,
        })
    }
}

pub(super) fn freeze(
    port: &Port,
    args: Coordinates,
    reads: Dependencies,
    at: usize,
    counts: &mut Counters,
) -> Result<Row> {
    let g = port.shape.geometry(args);
    g.validate(at)?;
    counts.built += 1;
    counts.bytes += port.args.len() as u64 * 8;
    Ok(Row {
        geometry: Arc::new(g),
        reads,
        args,
    })
}
