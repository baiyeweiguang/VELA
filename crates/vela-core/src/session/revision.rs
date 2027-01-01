//! Copy-on-write, project-local inputs. Background jobs never access the host filesystem.
use super::memory_error;
use super::project::Project;
use crate::scene::{Error, Result, Stats};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex, OnceLock, Weak,
    },
};

pub type Files = BTreeMap<String, Arc<str>>;
pub(super) type Key = [u8; 32];
type Sources = BTreeMap<String, Arc<Source>>;

/// An edit is relative to the unmodified baseline. Omit both offsets to replace a file.
/// `sha256`, when present, is the lowercase digest of that file's original UTF-8 bytes.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Patch {
    pub path: String,
    pub replace: Option<String>,
    pub start: Option<usize>,
    pub end: Option<usize>,
    pub sha256: Option<String>,
    #[serde(default)]
    pub delete: bool,
}

impl Patch {
    pub fn replace(path: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            replace: Some(text.into()),
            start: None,
            end: None,
            sha256: None,
            delete: false,
        }
    }
}

fn conflict(message: impl Into<String>) -> Error {
    Error::new("E_PATCH_CONFLICT", message, 0)
}

fn check_path(path: &str) -> Result<()> {
    if path.len() > 4096
        || path.contains(['\\', ':', '\0'])
        || path.split('/').any(|p| matches!(p, "" | "." | ".."))
    {
        return Err(conflict("Expected a normalized relative project path"));
    }
    Ok(())
}

pub(super) fn hex(key: Key) -> String {
    use std::fmt::Write;
    let mut text = String::with_capacity(64);
    for byte in key {
        write!(&mut text, "{byte:02x}").unwrap();
    }
    text
}

struct Source {
    text: Arc<str>,
    digest: Key,
    budget: Arc<Budget>,
}
impl Drop for Source {
    fn drop(&mut self) {
        self.budget
            .bytes
            .fetch_sub(self.text.len(), Ordering::Relaxed);
    }
}

struct Compiled {
    unit: Arc<Project>,
    /// Hash of exactly the source files the executable may read.
    inputs: Key,
}

struct Snapshot {
    entry: String,
    files: Sources,
    digest: Key,
    executable: OnceLock<Result<Compiled>>,
    budget: Arc<Budget>,
    map_bytes: usize,
}
impl Drop for Snapshot {
    fn drop(&mut self) {
        self.budget
            .bytes
            .fetch_sub(self.map_bytes, Ordering::Relaxed);
    }
}

struct Lease {
    id: u64,
    snapshot: Arc<Snapshot>,
    stats: Stats,
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.snapshot.budget.roots.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Clones and running jobs pin their own version. Dropping the last clone releases the root.
#[derive(Clone)]
pub struct Revision(Arc<Lease>);

impl Revision {
    pub fn id(&self) -> u64 {
        self.0.id
    }
    pub fn entry(&self) -> &str {
        &self.0.snapshot.entry
    }
    pub fn source(&self, path: &str) -> Option<&str> {
        self.0.snapshot.files.get(path).map(|s| s.text.as_ref())
    }
    pub fn file_digest(&self, path: &str) -> Option<String> {
        self.0.snapshot.files.get(path).map(|s| hex(s.digest))
    }
    pub fn digest(&self) -> String {
        hex(self.key())
    }
    pub(super) fn key(&self) -> Key {
        self.0.snapshot.digest
    }
    /// BindingState work attributed to this open or revise, once per lease.
    pub fn compile_stats(&self) -> &Stats {
        &self.0.stats
    }
    pub(super) fn executable(&self) -> &Project {
        self.compiled().unit.as_ref()
    }
    pub(super) fn work_key(&self) -> Key {
        self.compiled().inputs
    }
    fn compiled(&self) -> &Compiled {
        // Leases are issued only after successful compilation.
        self.0.snapshot.executable.get().unwrap().as_ref().unwrap()
    }
}
impl std::fmt::Debug for Revision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Revision")
            .field("id", &self.id())
            .field("entry", &self.entry())
            .finish()
    }
}

struct Budget {
    max: usize,
    bytes: AtomicUsize,
    roots: AtomicUsize,
}
impl Budget {
    fn reserve(&self, n: usize) -> Result<()> {
        self.bytes
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                used.checked_add(n).filter(|b| *b <= self.max)
            })
            .map(|_| ())
            .map_err(|_| memory_error("Project source budget exhausted"))
    }
}

#[derive(Default)]
struct Intern {
    sources: HashMap<Key, Weak<Source>>,
    snapshots: HashMap<Key, Weak<Snapshot>>,
    sweep_at: usize,
}

pub(super) struct Store {
    pool: Weak<super::Pool>,
    options: Arc<crate::Options>,
    project_prefix: OnceLock<Option<Sha256>>,
    incremental: bool,
    intern: Mutex<Intern>,
    budget: Arc<Budget>,
    next: AtomicU64,
}

impl Store {
    pub fn new(pool: &Arc<super::Pool>) -> Self {
        let config = pool.config();
        let mut options = config.options.clone();
        options.jobs = match options.jobs {
            0 => config.workers,
            n => n.min(config.workers),
        };
        Self {
            pool: Arc::downgrade(pool),
            incremental: config.reuse,
            options: Arc::new(options),
            project_prefix: OnceLock::new(),
            intern: Mutex::default(),
            next: AtomicU64::new(0),
            budget: Arc::new(Budget {
                max: config.source_bytes,
                bytes: AtomicUsize::new(0),
                roots: AtomicUsize::new(0),
            }),
        }
    }

    pub fn resident(&self) -> (usize, usize) {
        (
            self.budget.roots.load(Ordering::Relaxed),
            self.budget.bytes.load(Ordering::Relaxed),
        )
    }

    pub fn check(&self, rev: &Revision) -> Result<()> {
        if !Arc::ptr_eq(&self.budget, &rev.0.snapshot.budget) {
            return Err(Error::new(
                "E_REVISION_GONE",
                "Revision belongs to another workspace",
                0,
            ));
        }
        Ok(())
    }

    fn source(&self, text: Arc<str>) -> Result<Arc<Source>> {
        let digest: Key = Sha256::digest(text.as_bytes()).into();
        let mut index = self.intern.lock().unwrap();
        if let Some(source) = index.sources.get(&digest).and_then(Weak::upgrade) {
            return Ok(source);
        }
        // Invalid patches can fail before publish(). Sweep here too, with
        // amortized cost even when a project contains many live files.
        if index.sources.len() >= index.sweep_at {
            index.sources.retain(|_, v| v.strong_count() != 0);
            index.sweep_at = 64 + index.sources.len() * 2;
        }
        self.budget.reserve(text.len())?;
        let source = Arc::new(Source {
            text,
            digest,
            budget: self.budget.clone(),
        });
        index.sources.insert(digest, Arc::downgrade(&source));
        Ok(source)
    }

    pub fn open(&self, entry: &str, files: Files) -> Result<Revision> {
        check_path(entry)?;
        if self.options.module_root.is_some() || self.options.cache.is_some() {
            return Err(conflict(
                "Shared revisions require in-memory project inputs",
            ));
        }
        let mut sources = Sources::new();
        for (path, text) in files {
            check_path(&path)?;
            sources.insert(path, self.source(text)?);
        }
        self.publish(entry, sources, None, Vec::new())
    }

    pub fn revise(&self, base: &Revision, patch: Vec<Patch>) -> Result<Revision> {
        self.check(base)?;
        let mut grouped: BTreeMap<String, Vec<Patch>> = BTreeMap::new();
        for edit in patch {
            check_path(&edit.path)?;
            if let Some(hash) = &edit.sha256 {
                if base.file_digest(&edit.path).as_ref() != Some(hash) {
                    return Err(conflict(format!("Stale file digest for {}", edit.path)));
                }
            }
            grouped.entry(edit.path.clone()).or_default().push(edit);
        }

        // Every mutation is local. A failed edit or compile cannot publish a partial root.
        let mut files = base.0.snapshot.files.clone();
        let mut entry_edits = Vec::new();
        for (path, mut edits) in grouped {
            if edits.len() == 1 && edits[0].start.is_none() && edits[0].end.is_none() {
                let edit = edits.pop().unwrap();
                match (edit.delete, edit.replace) {
                    (true, None) if files.remove(&path).is_some() => (),
                    (false, Some(text)) => {
                        files.insert(path, self.source(text.into())?);
                    }
                    _ => return Err(conflict("Expected one whole-file replace or delete")),
                }
                continue;
            }
            let old = base
                .source(&path)
                .ok_or_else(|| conflict("Missing patch baseline"))?;
            edits.sort_by_key(|e| (e.start, e.end));
            let mut next = String::with_capacity(old.len());
            let mut previous = 0;
            let mut last_start = None;
            for edit in edits {
                let (Some(start), Some(end), Some(text), false) =
                    (edit.start, edit.end, edit.replace, edit.delete)
                else {
                    return Err(conflict("Expected non-overlapping start,end,replace edits"));
                };
                if start < previous
                    || start > end
                    || last_start == Some(start)
                    || !old.is_char_boundary(start)
                    || !old.is_char_boundary(end)
                {
                    return Err(conflict("Overlapping edits or invalid UTF-8 byte range"));
                }
                if path == base.entry() {
                    entry_edits.push(crate::ir::pages::Edit {
                        start,
                        end,
                        inserted: text.len(),
                    });
                }
                next.push_str(&old[previous..start]);
                next.push_str(&text);
                previous = end;
                last_start = Some(start);
            }
            next.push_str(&old[previous..]);
            files.insert(path, self.source(next.into())?);
        }
        self.publish(
            base.entry(),
            files,
            self.incremental.then_some(base),
            entry_edits,
        )
    }

    fn publish(
        &self,
        entry: &str,
        files: Sources,
        base: Option<&Revision>,
        edits: Vec<crate::ir::pages::Edit>,
    ) -> Result<Revision> {
        if !files.contains_key(entry) {
            return Err(conflict("Missing project entry"));
        }
        // Store options never change. Resume the same digest after the
        // serialized settings for every revision, including the first.
        let mut hash = self
            .project_prefix
            .get_or_init(|| {
                let mut prefix = Sha256::new_with_prefix(b"VELA/project/2");
                prefix.update(serde_json::to_vec(self.options.as_ref()).ok()?);
                Some(prefix)
            })
            .clone()
            .ok_or_else(|| conflict("Invalid project settings"))?;
        hash.update((entry.len() as u64).to_le_bytes());
        hash.update(entry.as_bytes());
        let mut map_bytes = entry.len();
        for (path, file) in &files {
            hash.update((path.len() as u64).to_le_bytes());
            hash.update(path.as_bytes());
            hash.update(file.digest);
            map_bytes += path.len() + std::mem::size_of::<(String, Arc<Source>)>();
        }
        let digest: Key = hash.finalize().into();
        let snapshot = {
            let mut index = self.intern.lock().unwrap();
            if let Some(snapshot) = index.snapshots.get(&digest).and_then(Weak::upgrade) {
                snapshot
            } else {
                self.budget.reserve(map_bytes)?;
                index.snapshots.retain(|_, v| v.strong_count() != 0);
                let snapshot = Arc::new(Snapshot {
                    files,
                    entry: entry.into(),
                    digest,
                    executable: OnceLock::new(),
                    budget: self.budget.clone(),
                    map_bytes,
                });
                index.snapshots.insert(digest, Arc::downgrade(&snapshot));
                snapshot
            }
        };
        // Only peers compiling the same immutable snapshot wait here.
        let mut stats = Stats::default();
        let compiled = snapshot
            .executable
            .get_or_init(|| {
                if let Some(previous) = base.map(Revision::compiled) {
                    if snapshot.dependencies(previous.unit.as_ref()) == Some(previous.inputs) {
                        stats.add("frontend_dependency_hits", 1);
                        return Ok(Compiled {
                            unit: previous.unit.clone(),
                            inputs: previous.inputs,
                        });
                    }
                }
                let input = snapshot
                    .files
                    .iter()
                    .map(|(name, s)| (name.clone(), s.text.clone()))
                    .collect();
                stats.add("frontend_compiles", 1);
                let unit = Arc::new(Project::prepare(
                    entry,
                    &input,
                    base.map(Revision::executable),
                    &mut stats,
                    self.options.clone(),
                    edits,
                    self.pool.clone(),
                )?);
                let inputs = snapshot.dependencies(unit.as_ref()).unwrap_or(digest);
                Ok(Compiled { unit, inputs })
            })
            .as_ref()
            .map_err(Clone::clone)?;
        if stats.0.is_empty() {
            stats.add("frontend_snapshot_hits", 1);
        }
        if !stats.0.contains_key("frontend_compiles") {
            stats.add("frontend_parsed_bytes", 0);
            let reused = std::iter::once(entry)
                .chain(compiled.unit.dependencies())
                .map(|name| snapshot.files[name].text.len() as u64)
                .sum();
            stats.add("frontend_reused_bytes", reused);
        }
        self.budget.roots.fetch_add(1, Ordering::Relaxed);
        Ok(Revision(Arc::new(Lease {
            id: self.next.fetch_add(1, Ordering::Relaxed),
            snapshot,
            stats,
        })))
    }
}

impl Snapshot {
    fn dependencies(&self, unit: &Project) -> Option<Key> {
        let names = unit.dependencies();
        let mut hash = Sha256::new_with_prefix(b"VELA/inputs/1");
        for name in std::iter::once(self.entry.as_str()).chain(names) {
            hash.update((name.len() as u64).to_le_bytes());
            hash.update(name.as_bytes());
            hash.update(self.files.get(name)?.digest);
        }
        Some(hash.finalize().into())
    }
}
