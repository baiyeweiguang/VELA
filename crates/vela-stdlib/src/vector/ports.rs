//! Shared, capacity-bound cache for immutable vector inputs.
use crate::vector::*;
use std::{collections::HashMap, sync::Arc};
use std::{collections::VecDeque, sync::Mutex};

type Key = [u8; 32];

#[derive(Clone)]
pub struct Material {
    pub fill: Option<Paint>,
    pub stroke: Option<Stroke>,
    pub even_odd: bool,
}

#[derive(Clone)]
pub enum Value {
    Geometry(Arc<Geometry>),
    Material(Arc<Material>),
    Transform(Transform),
    Instance(Transform, bool),
    Spatial(Arc<dyn std::any::Any + Send + Sync>, usize),
}
impl Value {
    fn weight(&self) -> usize {
        1 + match self {
            Self::Spatial(_, bytes) => bytes.div_ceil(256),
            Self::Geometry(g) => match g.as_ref() {
                Geometry::Path(p) => std::mem::size_of_val(p.as_ref()).div_ceil(256),
                _ => 0,
            },
            Self::Material(m) => m
                .stroke
                .as_ref()
                .map_or(0, |s| std::mem::size_of_val(s.dash.as_ref()).div_ceil(256)),
            _ => 0,
        }
    }
}
#[derive(Default)]
struct Cache {
    entries: HashMap<Key, Value>,
    order: VecDeque<Key>,
    weight: usize,
}

#[derive(Clone)]
pub struct Ports {
    cache: Arc<Mutex<Cache>>,
    capacity: usize,
}
impl Ports {
    pub fn new(capacity: usize) -> Self {
        Self {
            cache: Default::default(),
            capacity,
        }
    }
    // Immutable 3D intermediates share the same weighted capacity as 2D
    // geometry. Their keys are domain separated. A type mismatch is a miss.
    pub fn spatial<T: Send + Sync + 'static>(&self, key: Key) -> Option<Arc<T>> {
        let Value::Spatial(data, _) = self.get(key)? else {
            return None;
        };
        data.downcast().ok()
    }
    pub fn put_spatial<T: Send + Sync + 'static>(&self, key: Key, value: Arc<T>, bytes: usize) {
        self.put(key, Value::Spatial(value, bytes));
    }
    pub fn get(&self, key: Key) -> Option<Value> {
        self.cache.lock().unwrap().entries.get(&key).cloned()
    }
    pub fn put(&self, key: Key, value: Value) {
        let n = value.weight();
        if n > self.capacity {
            return;
        }
        let mut cache = self.cache.lock().unwrap();
        if cache.entries.contains_key(&key) {
            return;
        }
        while cache.weight > self.capacity - n {
            let oldest = cache.order.pop_front().unwrap();
            cache.weight -= cache.entries.remove(&oldest).unwrap().weight();
        }
        cache.entries.insert(key, value);
        cache.order.push_back(key);
        cache.weight += n;
    }
}
