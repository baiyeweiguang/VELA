//! One scheduler per trust boundary. Jobs share immutable snapshots and in-flight work.
pub use crate::cache;
mod object;
mod project;
mod protocol;
mod query;
mod revision;
mod scheduler;
#[cfg(test)]
mod tests;

use crate::scene::{Bindings, CancelToken, Error, Result};
pub use object::{Expectation, ObjectQuery};
pub use protocol::{serve, Observation};
pub use query::{BoundQuery, Counterexample, Product, Query, Response};
pub use revision::{Files, Patch, Revision};
pub(crate) use scheduler::Pool;
use std::sync::{mpsc, Arc};

pub(crate) const MAX_WORKERS: usize = 128;
pub(crate) fn default_workers() -> usize {
    std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(8)
}

#[derive(Clone, Debug)]
pub struct Config {
    /// Frozen compiler settings for this in-memory project.
    pub options: crate::Options,
    pub workers: usize,
    pub max_requests: usize,
    /// Shared source payloads and file maps across all live revisions.
    pub source_bytes: usize,
    /// Bound programs, final products and instantiated scenes, excluding the independent port and tile caches.
    pub cache_bytes: usize,
    /// Independent vector path/tile budget and weighted program cache capacity.
    pub tile_bytes: usize,
    pub port_entries: usize,
    /// Separate limits for queued scene data and for concurrent frame
    /// reservations (scene, plan, isolated layers and output). These estimates
    /// do not include arbitrary host compiler or third-party allocations.
    pub scratch_bytes: usize,
    /// Output leases, shared across revisions of the same stdio session.
    pub blob_bytes: usize,
    pub blob_handles: usize,
    pub reuse: bool,
    /// Disable reuse and rasterize the full viewport before cropping.
    pub reference: bool,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            options: Default::default(),
            workers: default_workers(),
            max_requests: 512,
            source_bytes: 64 << 20,
            cache_bytes: 128 << 20,
            tile_bytes: 64 << 20,
            port_entries: 16_384,
            scratch_bytes: 256 << 20,
            blob_bytes: 128 << 20,
            blob_handles: 4096,
            reuse: true,
            reference: false,
        }
    }
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct Resident {
    pub roots: usize,
    pub source_bytes: usize,
    pub cache_bytes: usize,
    pub scratch_bytes: usize,
    pub tile_bytes: usize,
    pub queued_scene_bytes: usize,
    pub requests: usize,
    pub jobs: usize,
}

#[derive(Clone)]
pub struct Engine {
    store: Arc<revision::Store>,
    pool: Arc<scheduler::Pool>,
}

fn memory_error(message: &str) -> Error {
    Error::new("E_MEMORY_BUDGET", message, 0)
}

impl Default for Engine {
    fn default() -> Self {
        Self::new(Config::default())
    }
}
impl Engine {
    pub fn new(config: Config) -> Self {
        let pool = Arc::new(Pool::new(config));
        Self {
            store: Arc::new(revision::Store::new(&pool)),
            pool,
        }
    }

    pub fn open(&self, entry: &str, files: Files) -> Result<Revision> {
        self.store.open(entry, files)
    }
    pub fn revise(&self, base: &Revision, patch: Vec<Patch>) -> Result<Revision> {
        self.store.revise(base, patch)
    }
    pub fn resident(&self) -> Resident {
        let (roots, source_bytes) = self.store.resident();
        Resident {
            roots,
            source_bytes,
            ..self.pool.resident()
        }
    }

    pub fn evaluate(
        &self,
        rev: &Revision,
        bindings: &Bindings,
        query: impl Into<BoundQuery>,
        cancel: &CancelToken,
    ) -> Result<Response> {
        let (tx, rx) = mpsc::channel();
        self.submit(
            rev,
            bindings,
            query,
            cancel.clone(),
            Box::new(move |result| {
                let _ = tx.send(result);
            }),
        )?;
        rx.recv()
            .map_err(|_| Error::new("E_WORKER", "Worker unavailable", 0))?
    }

    fn submit(
        &self,
        rev: &Revision,
        bindings: &Bindings,
        query: impl Into<BoundQuery>,
        cancel: CancelToken,
        send: scheduler::Reply,
    ) -> Result<()> {
        self.store.check(rev)?;
        if bindings.values().any(|v| !v.is_finite()) {
            return Err(Error::new("E_PARAM", "Expected finite numeric inputs", 0));
        }
        cancel.check()?;
        let BoundQuery { query, inputs } = query.into();
        query.validate()?;
        self.pool.submit(rev, bindings, query, inputs, cancel, send)
    }
}
