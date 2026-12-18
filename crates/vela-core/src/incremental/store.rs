//! A bounded graph of immutable data products. Objects are written before
//! their checksummed index. A miss, damaged object or I/O failure can always
//! fall back to executing the program normally.

use super::*;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

const MAX_CACHE: usize = 256 << 20;
const MAX_OBJECT: usize = 64 << 20;
const MAX_INDEX: usize = 16 << 20;
const MAX_KEYS: usize = 8192;
const HISTORY: usize = 8;

fn abi() -> Json {
    json!([
        "vela-incremental-rust-1",
        crate::VERSION,
        std::env::consts::ARCH,
        std::env::consts::OS,
        usize::BITS,
        cfg!(target_endian = "little")
    ])
}

pub(super) fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

pub(super) fn fingerprint(data: &impl Serialize) -> String {
    let mut sha = Sha256::new();
    serde_json::to_writer(&mut sha, data).expect("serializable fingerprint");
    format!("{:x}", sha.finalize())
}

fn valid_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn checked(path: &Path, limit: usize, id: Option<&str>) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return None;
    }
    let mut data = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(limit as u64 + 1)
        .read_to_end(&mut data)
        .ok()?;
    if data.len() > limit {
        return None;
    }
    if let Some(id) = id {
        if digest(&data) != id {
            return None;
        }
    } else {
        if data.get(64) != Some(&b'\n') || digest(&data[65..]).as_bytes() != &data[..64] {
            return None;
        }
        data.drain(..65);
    }
    Some(data)
}

fn atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    static SEQUENCE: AtomicUsize = AtomicUsize::new(0);
    let n = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temporary = path.with_extension(format!("{}.{}.tmp", std::process::id(), n));
    let mut file = fs::File::create_new(&temporary)?;
    let result = file.write_all(data).and_then(|_| file.flush());
    drop(file);
    let result = result.and_then(|_| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct Row {
    pub kind: String,
    pub inputs: String,
    pub reads: Vec<String>,
    pub out: String,
    pub meta: Json,
    pub size: usize,
}

type Graph = IndexMap<String, Vec<Row>>;

fn index(root: &Path) -> Option<(Json, Graph)> {
    let data = checked(&root.join("dep-graph.bin"), MAX_INDEX, None)?;
    let (abi, graph): (Json, Graph) = serde_json::from_slice(&data).ok()?;
    if !abi.get(0)?.as_str()?.starts_with("vela-incremental-rust-")
        || graph.len() > MAX_KEYS
        || graph.iter().any(|(id, rows)| {
            !valid_id(id)
                || rows.len() > HISTORY
                || rows
                    .iter()
                    .any(|r| !valid_id(&r.out) || r.size > MAX_OBJECT)
        })
    {
        return None;
    }
    Some((abi, graph))
}

/// Object names from a verified previous index. Only these files belong to
/// this entry. Other files in the objects directory must be left alone.
pub fn object_names(root: &Path) -> HashSet<String> {
    if root.is_symlink() || root.join("objects").is_symlink() {
        return HashSet::new();
    }
    index(root)
        .map(|(_, graph)| graph.into_values().flatten().map(|r| r.out).collect())
        .unwrap_or_default()
}

pub(super) struct Store {
    root: PathBuf,
    graph: Graph,
    prior: HashSet<String>,
    pending: HashMap<String, Vec<u8>>,
    bytes: usize,
}

impl Store {
    fn open(root: PathBuf) -> Self {
        let (version, mut graph) = if root.is_symlink() || root.join("objects").is_symlink() {
            Default::default()
        } else {
            index(&root).unwrap_or_default()
        };
        let prior = graph.values().flatten().map(|r| r.out.clone()).collect();
        if version != abi() {
            graph.clear();
        }
        Self {
            root,
            graph,
            prior,
            pending: HashMap::new(),
            bytes: 0,
        }
    }

    fn commit(&mut self, stats: &mut Json) -> io::Result<()> {
        let objects = self.root.join("objects");
        fs::create_dir_all(&self.root)?;
        if self.root.is_symlink() || objects.is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid cache directory",
            ));
        }
        fs::create_dir_all(&objects)?;
        let mut live = HashSet::new();
        let mut graph = Graph::new();
        let mut bytes = 0;
        for (key, rows) in self.graph.iter().rev() {
            if graph.len() == MAX_KEYS {
                break;
            }
            for row in rows {
                if !live.contains(&row.out) {
                    if bytes + row.size > MAX_CACHE {
                        continue;
                    }
                    bytes += row.size;
                    live.insert(row.out.clone());
                }
                graph.entry(key.clone()).or_default().push(row.clone());
            }
        }
        graph.reverse();
        let data = serde_json::to_vec(&(abi(), graph))?;
        if data.len() + 65 > MAX_INDEX {
            return Ok(());
        }
        for id in &live {
            if let Some(data) = self.pending.get(id) {
                atomic(&objects.join(id), data)?;
                bump(stats, "written_bytes", data.len());
            }
        }
        let mut record = digest(&data).into_bytes();
        record.push(b'\n');
        record.extend_from_slice(&data);
        atomic(&self.root.join("dep-graph.bin"), &record)?;
        for id in self.prior.difference(&live) {
            let _ = fs::remove_file(objects.join(id));
        }
        self.prior = live;
        self.pending.clear();
        self.bytes = 0;
        Ok(())
    }
}

fn bump(stats: &mut Json, k: &str, n: usize) {
    stats[k] = json!(stats[k]
        .as_u64()
        .unwrap_or_default()
        .saturating_add(n as u64));
}

pub fn enabled(vm: &Vm) -> bool {
    vm.options.cache.is_some()
        && !vm.options.steps
        && vm.cancel.is_none()
        && vm.on_event.is_none()
        && !vm.options.snapshots
}

fn store(vm: &mut Vm) -> &mut Store {
    vm.cache
        .store
        .get_or_insert_with(|| Store::open(vm.options.cache.clone().unwrap()))
}

pub(super) fn candidates(vm: &mut Vm, key: &str) -> Vec<Row> {
    store(vm).graph.get(key).cloned().unwrap_or_default()
}

pub(super) fn get(vm: &mut Vm, key: &str, row: &Row) -> Option<Vec<u8>> {
    let db = store(vm);
    let pending = db.pending.get(&row.out);
    let loaded = if let Some(data) = pending {
        Some(data.clone())
    } else {
        let objects = db.root.join("objects");
        if db.root.is_symlink() || objects.is_symlink() {
            None
        } else {
            checked(&objects.join(&row.out), MAX_OBJECT, Some(&row.out))
        }
    };
    let Some(data) = loaded.filter(|b| b.len() == row.size) else {
        bump(&mut vm.cache_stats, "invalid", 1);
        return None;
    };
    let read = pending.is_none();
    if let Some(mut rows) = db.graph.shift_remove(key) {
        if let Some(i) = rows
            .iter()
            .position(|r| r.out == row.out && r.inputs == row.inputs)
        {
            let hit = rows.remove(i);
            rows.insert(0, hit);
        }
        db.graph.insert(key.to_string(), rows);
    }
    if read {
        bump(&mut vm.cache_stats, "read_bytes", data.len());
    }
    bump(&mut vm.cache_stats, &format!("{}_hits", row.kind), 1);
    Some(data)
}

pub(super) fn put(
    vm: &mut Vm,
    key: String,
    kind: &str,
    inputs: String,
    reads: Vec<String>,
    data: Vec<u8>,
    meta: Json,
) {
    // A standalone SVG request may consult a project cache, but must
    // never publish or report new records in its read-only preview.
    if vm.options.svg_only {
        return;
    }
    let db = store(vm);
    if data.len() > MAX_OBJECT || db.bytes + data.len() > MAX_CACHE {
        return;
    }
    let out = digest(&data);
    let mut rows = db.graph.shift_remove(&key).unwrap_or_default();
    let unchanged = rows.first().is_some_and(|r| r.out == out);
    rows.retain(|r| r.inputs != inputs || r.meta["stream"] != meta["stream"]);
    rows.truncate(HISTORY - 1);
    let size = data.len();
    if !db.pending.contains_key(&out) {
        db.bytes += size;
        db.pending.insert(out.clone(), data);
    }
    rows.insert(
        0,
        Row {
            kind: kind.into(),
            reads,
            inputs,
            out,
            meta,
            size,
        },
    );
    db.graph.insert(key, rows);
    if unchanged {
        bump(&mut vm.cache_stats, "unchanged", 1);
    }
    bump(&mut vm.cache_stats, &format!("{kind}_stores"), 1);
}

pub fn product_get(vm: &mut Vm, kind: &str, key: &[u8]) -> Option<Vec<u8>> {
    if !enabled(vm) {
        return None;
    }
    let key = fingerprint(&(kind, digest(key)));
    candidates(vm, &key)
        .into_iter()
        .find_map(|r| get(vm, &key, &r))
}

pub fn product_put(vm: &mut Vm, kind: &str, key: &[u8], data: Vec<u8>) {
    if !enabled(vm) {
        return;
    }
    let key = fingerprint(&(kind, digest(key)));
    put(vm, key.clone(), kind, key, vec![], data, Json::Null)
}

impl Vm {
    pub fn save_cache(&mut self) -> Result<()> {
        if enabled(self) {
            let mut stats = std::mem::take(&mut self.cache_stats);
            if store(self).commit(&mut stats).is_err() {
                bump(&mut stats, "write_errors", 1);
            }
            self.cache_stats = stats;
        }
        Ok(())
    }
}

pub fn index_valid(path: &Path) -> bool {
    path.file_name().is_some_and(|n| n == "dep-graph.bin")
        && path
            .parent()
            .is_some_and(|root| !root.is_symlink() && index(root).is_some())
}
