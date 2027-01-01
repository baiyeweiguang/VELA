//! Standard project paths. Only records with known checksums grant ownership
//! of build products. Never interpret filenames from a record as paths.
use super::{hash, File, Input, Result};
use serde_json::{json, Value as Json};
use std::{
    fs,
    io::Write,
    path::{Component, Path, PathBuf},
};

pub const RECORD: &str = "vela-products.json";
const FORMAT: &str = "vela-products-1";
pub fn append(prefix: &Path, ext: &str) -> PathBuf {
    let mut name = prefix.as_os_str().to_os_string();
    name.push(".");
    name.push(ext);
    name.into()
}
pub fn resolve(path: &Path) -> Result<PathBuf> {
    let abs = std::path::absolute(path)?;
    let mut resolved = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::CurDir => continue,
            Component::ParentDir => {
                resolved.pop();
            }
            _ => resolved.push(c),
        }
        if resolved.is_symlink() {
            resolved = resolved.canonicalize()?;
        }
    }
    // Even when the file has not been created, compare it under the same
    // canonical directory spelling as existing files (including Windows).
    let base = resolved
        .ancestors()
        .find(|p| p.exists())
        .ok_or("No existing parent directory")?;
    let mut path = base.canonicalize()?;
    if base != resolved.as_path() {
        path.push(resolved.strip_prefix(base)?);
    }
    Ok(path)
}
pub fn safe(path: &Path) -> Result<()> {
    if path.ancestors().any(|p| p.is_symlink()) {
        return Err(format!(
            "Build paths cannot contain a symbolic link ({})",
            path.display()
        )
        .into());
    }
    Ok(())
}
pub fn reserved(path: &Path) -> Result<()> {
    if path.as_os_str() == "-" {
        return Ok(());
    }
    let path = resolve(path)?;
    if !path.starts_with(resolve(Path::new("build"))?) {
        return Ok(());
    }
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let parent = path.parent().unwrap_or(Path::new(""));
    if matches!(
        name.as_str(),
        RECORD | "dep-graph.bin" | "build.map.json" | "release.map.json"
    ) || parent.ends_with("objects") && parent.parent().is_some_and(|p| p.join(RECORD).is_file())
    {
        return Err(format!(
            "Output would overwrite a build record or intermediate file ({})",
            path.display()
        )
        .into());
    }
    Ok(())
}

pub fn destinations(input: &Input, paths: &[&Path], project: bool) -> Result<Vec<PathBuf>> {
    let mut outputs: Vec<PathBuf> = Vec::new();
    let mut stdout = false;
    let src = (!input.stdin())
        .then(|| resolve(&input.input))
        .transpose()?;
    for &p in paths {
        if p.as_os_str() == "-" {
            if stdout {
                return Err("Only one output can use stdout".into());
            }
            stdout = true;
            continue;
        }
        if !project {
            reserved(p)?
        }
        let resolved = resolve(p)?;
        if src.as_ref().is_some_and(|x| resolved.starts_with(x)) {
            return Err("Input and output files must be distinct".into());
        }
        if outputs
            .iter()
            .any(|x| resolved.starts_with(x) || x.starts_with(&resolved))
        {
            return Err("Output paths conflict".into());
        }
        outputs.push(resolved);
    }
    Ok(outputs)
}

pub struct Project {
    pub prefix: PathBuf,
    pub directory: PathBuf,
    pub mapping: PathBuf,
    profile: &'static str,
}
impl Project {
    pub fn new(input: &Path, release: bool) -> Result<Self> {
        let path = resolve(input)?;
        let stem = path
            .file_stem()
            .ok_or("The entry filename must provide a valid project name")?
            .to_string_lossy();
        if matches!(stem.as_ref(), "" | "." | "..") {
            return Err("The entry filename must provide a valid project name".into());
        }
        let relative = match path.strip_prefix(resolve(Path::new("."))?) {
            Ok(rel) => rel.with_extension(""),
            Err(_) => PathBuf::from(format!(
                "{stem}-{}",
                &hash(path.to_string_lossy().as_bytes())[..12]
            )),
        };
        Ok(Self::from_relative(&relative, release))
    }
    pub fn from_relative(relative: &Path, release: bool) -> Self {
        let profile = if release { "release" } else { "build" };
        let prefix = Path::new(profile).join(relative);
        let directory = Path::new("build").join(relative);
        let mapping = directory.join(format!("{profile}.map.json"));
        Self {
            prefix,
            directory,
            mapping,
            profile,
        }
    }
    pub fn check_program(&self) -> Result<()> {
        safe(&self.directory.join(RECORD))?;
        safe(&append(&self.prefix, "vprog"))
    }
    pub fn check(&self) -> Result<()> {
        for name in [RECORD, "objects", "dep-graph.bin"] {
            safe(&self.directory.join(name))?
        }
        for ext in ["svg", "wav"] {
            safe(&append(&self.prefix, ext))?
        }
        safe(&self.mapping)?;
        if self.mapping.exists()
            && !matches_hash(
                &self.mapping,
                &read_record(&self.directory)[self.profile]["map"],
            )
        {
            return Err(format!(
                "Refusing to overwrite an untracked or modified source map ({})",
                self.mapping.display()
            )
            .into());
        }
        Ok(())
    }
    pub fn can_read_cache(&self) -> bool {
        [RECORD, "objects", "dep-graph.bin"]
            .iter()
            .all(|s| safe(&self.directory.join(s)).is_ok())
            && !read_record(&self.directory).is_null()
            && vela_core::cache::index_valid(&self.directory.join("dep-graph.bin"))
    }
    pub fn record(&self, files: &[File]) -> Result<()> {
        let mut record = read_record(&self.directory);
        if record.is_null() {
            record = json!({"format":FORMAT})
        }
        let program = files.iter().any(|f| f.kind == "program");
        let mut current = if program && record[self.profile].is_object() {
            record[self.profile].clone()
        } else {
            json!({})
        };
        if let Some(old) = record[self.profile].get("vprog") {
            current["vprog"] = old.clone()
        }

        for file in files {
            let key = match file.kind {
                "program" => "vprog",
                "svg" | "wav" => file.kind,
                "source_map" => "map",
                _ => continue,
            };
            current[key] = json!(hash(file.data));
        }
        let previous = &record[self.profile];
        if !program && current["wav"].is_null() {
            remove(&append(&self.prefix, "wav"), &previous["wav"])?
        }
        record[self.profile] = current;
        fs::create_dir_all(&self.directory)?;
        let mut tmp = tempfile::NamedTempFile::new_in(&self.directory)?;
        tmp.write_all(&serde_json::to_vec(&record)?)?;
        tmp.persist(self.directory.join(RECORD))?;
        Ok(())
    }
}

pub fn read_record(dir: &Path) -> Json {
    let path = dir.join(RECORD);
    if path.is_symlink() || !path.is_file() || !path.metadata().is_ok_and(|m| m.len() <= 4096) {
        return Json::Null;
    }
    let Some(record): Option<Json> = fs::read(path)
        .ok()
        .and_then(|data| serde_json::from_slice(&data).ok())
    else {
        return Json::Null;
    };
    if record["format"] != FORMAT
        || ["build", "release"]
            .iter()
            .any(|&k| record.get(k).is_some_and(|v| !v.is_object()))
    {
        return Json::Null;
    }
    record
}
pub fn source_map(meta: &Json) -> Result<Vec<u8>> {
    let mut map = json!({});
    for field in [
        "source",
        "source_sha256",
        "program_sha256",
        "output_sha256",
        "opaque",
        "sources",
        "inspection",
    ] {
        if let Some(v) = meta.get(field) {
            map[field] = v.clone()
        }
    }
    map["origins"] = Json::Array(
        meta["origins"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| v["name"].as_str().is_some_and(|n| !n.starts_with('!')))
            .cloned()
            .collect(),
    );
    Ok(serde_json::to_vec(&map)?)
}
fn matches_hash(p: &Path, digest: &Json) -> bool {
    digest.is_string()
        && !p.is_symlink()
        && p.is_file()
        && fs::read(p).is_ok_and(|data| hash(&data) == *digest)
}
fn remove(path: &Path, digest: &Json) -> Result<()> {
    if matches_hash(path, digest) {
        fs::remove_file(path)?
    }
    Ok(())
}

pub fn clean() -> Result<()> {
    let root = Path::new("build");
    safe(root)?;
    if !root.is_dir() {
        return Ok(());
    }
    let mut pending = vec![root.to_owned()];
    let mut folders = vec![];
    while let Some(directory) = pending.pop() {
        if !directory.is_dir() || directory.is_symlink() {
            continue;
        }
        for item in fs::read_dir(&directory)? {
            let item = item?;
            if item.file_type()?.is_dir() {
                pending.push(item.path())
            }
        }
        if directory == root {
            continue;
        }
        let record = read_record(&directory);
        if record.is_null() {
            continue;
        }
        let relative = directory.strip_prefix(root)?;
        for profile in ["build", "release"] {
            let Some(row) = record.get(profile) else {
                continue;
            };
            let p = Project::from_relative(relative, profile == "release");
            if let Some(parent) = p.prefix.parent() {
                safe(parent)?
            }
            for ext in ["svg", "wav", "vprog"] {
                remove(&append(&p.prefix, ext), &row[ext])?
            }
            remove(&p.mapping, &row["map"])?;
            folders.extend(p.prefix.ancestors().skip(1).map(Path::to_owned));
        }
        clean_cache(&directory)?;
        fs::remove_file(directory.join(RECORD))?;
        folders.extend(directory.ancestors().map(Path::to_owned));
    }
    folders.sort_by_key(|f| std::cmp::Reverse(f.components().count()));
    for f in folders {
        if !f.as_os_str().is_empty() && !f.is_symlink() {
            let _ = fs::remove_dir(f);
        }
    }
    Ok(())
}

fn clean_cache(directory: &Path) -> Result<()> {
    use vela_core::cache::{index_valid, object_names};
    let index = directory.join("dep-graph.bin");
    if !index_valid(&index) {
        return Ok(());
    }
    let objects = directory.join("objects");
    if objects.is_dir() && !objects.is_symlink() {
        for id in object_names(directory) {
            let file = objects.join(&id);
            remove(&file, &Json::String(id))?;
        }
        let _ = fs::remove_dir(objects);
    }
    fs::remove_file(index)?;
    Ok(())
}
