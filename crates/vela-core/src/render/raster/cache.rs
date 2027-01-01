//! Workspace-local, byte-bounded LRU. Never store a scene, revision or origin here.
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
};
use tiny_skia::Path;

pub(super) type Key = [u8; 32];

#[derive(Clone)]
pub(super) enum Block {
    Path(Arc<Path>),
    Pixels(Arc<[u8]>),
    Layer(Surface),
    Frame(Arc<super::plan::pages::Snapshot>),
}

#[derive(Clone)]
pub(super) struct Surface {
    pub rect: [u32; 4],
    pub pixels: Arc<[u8]>,
}

impl Block {
    fn bytes(&self) -> usize {
        // Charge metadata too, so a stream of single-pixel requests stays bounded.
        256 + match self {
            Self::Path(path) => path.verbs().len() + std::mem::size_of_val(path.points()),
            Self::Pixels(bytes) => bytes.len(),
            Self::Layer(surface) => surface.pixels.len(),
            Self::Frame(frame) => frame.bytes(),
        }
    }
}

#[derive(Default)]
struct Store {
    clock: u64,
    bytes: usize,
    items: HashMap<Key, (u64, Block)>,
    ages: BTreeMap<u64, Key>,
}

pub struct RenderCache {
    limit: usize,
    store: Mutex<Store>,
}

impl Default for RenderCache {
    fn default() -> Self {
        Self::new(64 << 20)
    }
}

impl RenderCache {
    pub fn new(bytes: usize) -> Self {
        Self {
            limit: bytes,
            store: Mutex::default(),
        }
    }

    pub fn bytes(&self) -> usize {
        self.store.lock().unwrap().bytes
    }

    pub fn clear(&self) {
        *self.store.lock().unwrap() = Store::default();
    }

    pub(super) fn enabled(&self) -> bool {
        self.limit != 0
    }

    pub(super) fn get(&self, key: &Key) -> Option<Block> {
        if self.limit == 0 {
            return None;
        }
        let mut store = self.store.lock().unwrap();
        let stamp = store.clock;
        let (age, value) = store.items.get_mut(key)?;
        let old = std::mem::replace(age, stamp);
        let result = value.clone();
        store.ages.remove(&old);
        store.ages.insert(stamp, *key);
        store.clock += 1;
        Some(result)
    }

    /// Transfer a cached surface to one painter. Readers of previous frames
    /// keep their own immutable bytes, even during concurrent observations.
    pub(super) fn take(&self, key: &Key) -> Option<Block> {
        if !self.enabled() {
            return None;
        }
        let mut store = self.store.lock().unwrap();
        let (age, value) = store.items.remove(key)?;
        store.ages.remove(&age);
        store.bytes -= value.bytes();
        Some(value)
    }

    pub(super) fn put(&self, key: Key, value: Block) {
        let size = value.bytes();
        if size > self.limit {
            return;
        }
        let mut store = self.store.lock().unwrap();
        if store.items.contains_key(&key) {
            return;
        }
        while store.bytes > self.limit - size {
            let (_, oldest) = store.ages.pop_first().unwrap();
            let (_, old) = store.items.remove(&oldest).unwrap();
            store.bytes -= old.bytes();
        }
        let stamp = store.clock;
        store.clock += 1;
        store.bytes += size;
        store.ages.insert(stamp, key);
        store.items.insert(key, (stamp, value));
    }
}
