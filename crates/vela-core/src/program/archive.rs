//! A deterministic portable program contains no process-local identities,
//! initialized values, executable code or host credentials.
mod unit;
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use flate2::{read::ZlibDecoder, write::ZlibEncoder, Compression};
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    path::{Component, Path},
};
pub(super) use unit::validate_imports;

const MAGIC: &str = concat!("VELA/", env!("CARGO_PKG_VERSION"), "/linked-2 ");

#[derive(Serialize, Deserialize)]
struct Archive<T> {
    modules: Vec<(String, Arc<str>)>,
    via: Vec<Option<(usize, usize)>>,
    graph: T,
}

fn invalid() -> Error {
    Error::new(
        0,
        "E_PROGRAM",
        "Invalid or incompatible program. Rebuild it from source",
    )
}

impl Output<Vec<u8>> {
    pub const PROGRAM: Self = Self {
        target: Target::Archive,
        at: Time(0, 1),
        emit: |vm, p, _| vm.encode_program(p),
    };
}

fn decode<T: serde::de::DeserializeOwned>(
    data: &str,
    magic: &str,
    max: usize,
) -> Result<(T, usize)> {
    let (head, payload) = data.split_once('\n').ok_or_else(invalid)?;
    if head.strip_prefix(magic) != Some(format!("{:x}", Sha256::digest(payload)).as_str()) {
        return Err(invalid());
    }
    let compressed = STANDARD.decode(payload).map_err(|_| invalid())?;
    let mut bytes = Vec::new();
    let mut decoder = ZlibDecoder::new(&compressed[..]);
    decoder
        .by_ref()
        .take(max.saturating_add(1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid())?;
    if bytes.len() > max || decoder.total_in() != compressed.len() as u64 {
        return Err(invalid());
    }
    let mut d = serde_json::Deserializer::from_slice(&bytes);
    d.disable_recursion_limit();
    let a = T::deserialize(&mut d).map_err(|_| invalid())?;
    d.end().map_err(|_| invalid())?;
    Ok((a, bytes.len()))
}
fn portable_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['\\', ':'])
        && Path::new(name)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}
fn decode_graph<T: serde::de::DeserializeOwned>(data: &str, max: usize) -> Result<Archive<T>> {
    if data.len() > max {
        return Err(invalid());
    }
    let (a, _) = decode::<Archive<T>>(data, MAGIC, max)?;
    if a.modules.is_empty()
        || a.modules.len() != a.via.len()
        || a.via[0].is_some()
        || a.via
            .iter()
            .enumerate()
            .skip(1)
            .any(|(i, v)| v.is_none_or(|(parent, _)| parent >= i))
        || a.modules.iter().any(|(name, _)| !portable_name(name))
    {
        return Err(invalid());
    }
    Ok(a)
}
impl Execution {
    pub fn program_sources(data: &str) -> Result<Vec<Source>> {
        Ok(
            decode_graph::<serde::de::IgnoredAny>(data, Limits::default().export_bytes)?
                .modules
                .into_iter()
                .map(|(name, text)| Source::shared(name, text))
                .collect(),
        )
    }
    pub(super) fn archive_name(&self, graph: &modules::Graph, file: usize) -> Result<String> {
        let source = &self.sources[file];
        let name = if graph.relative_names {
            source.name.clone()
        } else if graph.units.len() == 1
            && self.options.module_root.is_none()
            && (graph.units[0].program.imports.is_empty() || !portable_name(&source.name))
        {
            // Standard imports need no project root. Keep absolute source
            // paths out of single-file archives even with --no-imports.
            Path::new(&source.name)
                .file_name()
                .and_then(|f| f.to_str())
                .filter(|name| portable_name(name))
                .unwrap_or("entry.vela")
                .to_owned()
        } else {
            self.project_path(file)?
        };
        if !portable_name(&name) {
            return Err(Error::new(
                0,
                "E_IMPORT_PATH",
                "Archive needs project-relative module names",
            ));
        }
        Ok(name)
    }
    fn encode_program(&self, p: &Program) -> Result<Vec<u8>> {
        let mut modules = Vec::new();
        for (file, source) in p.sources().iter().enumerate() {
            let name = match p.0.facts.module_names.get(file) {
                Some(name) => name.clone(),
                None => self.archive_name(p.graph(), file)?,
            };
            modules.push((name, source.text.clone()));
        }
        self.encode(
            MAGIC,
            &Archive {
                modules,
                via: p.0.via.clone(),
                graph: p.graph(),
            },
        )
    }
    fn encode(&self, magic: &str, value: &impl Serialize) -> Result<Vec<u8>> {
        let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
        serde_json::to_writer(&mut z, value).map_err(|_| invalid())?;
        z.try_finish().map_err(|_| invalid())?;
        let raw = z.total_in() as usize;
        let payload = STANDARD.encode(z.finish().map_err(|_| invalid())?);
        let out = format!("{magic}{:x}\n{payload}", Sha256::digest(&payload));
        let size = raw.max(out.len());
        if size > self.budget.limits.export_bytes {
            return Err(self.budget.exceeded(0, "export_bytes", size));
        }
        Ok(out.into_bytes())
    }
    /// Decode a trusted compiler output. The digest detects corruption, not authorship.
    pub fn load_program(&mut self, data: &str) -> Result<Program> {
        self.begin_entry()?;
        if data.len() > self.budget.limits.export_bytes {
            return Err(self.budget.exceeded(0, "export_bytes", data.len()));
        }
        if data.starts_with(unit::MAGIC) {
            return Err(Error::new(
                0,
                "E_PROGRAM",
                "Unlinked unit. Use vela link to build an executable program",
            ));
        }
        let Archive {
            modules,
            via,
            mut graph,
        } = decode_graph::<modules::Graph>(data, self.budget.limits.export_bytes)?;
        let n = modules.len();
        if n - 1 > self.budget.limits.modules {
            return Err(self.budget.exceeded(0, "modules", n - 1));
        }
        if n != graph.units.len()
            || graph.order.len() != n
            || graph.order.last() != Some(&0)
            || graph.charges.iter().any(|&(i, _, _, _)| i >= n)
        {
            return Err(invalid());
        }
        let mut seen = vec![false; n];
        for &i in &graph.order {
            if i >= n
                || seen[i]
                || graph.units[i].depth == 0
                // Loading bypasses module resolution. Reject unsupported imports
                // even when their bindings are never referenced.
                || graph.units[i].program.imports.iter().any(|imp| {
                    !imp.path.starts_with("std:") && modules::normalize(&modules[i].0, &imp.path, imp.at)
                        .map_or(true, |path| !path.ends_with(".vela"))
                })
                || graph.units[i].imports.iter().any(|(_, j, name)| {
                    *j >= n || !seen[*j] || !graph.units[*j].program.exports.contains(name)
                })
            {
                return Err(invalid());
            }
            seen[i] = true;
        }
        for ((name, src), unit) in modules.into_iter().zip(&mut graph.units) {
            self.source_bytes += src.len();
            if self.source_bytes > self.budget.limits.source_bytes {
                return Err(self.budget.exceeded(0, "source_bytes", self.source_bytes));
            }
            let file = self.options.module_root.as_ref().map_or_else(
                || name.clone(),
                |r| {
                    dunce::simplified(&r.join(&name))
                        .to_string_lossy()
                        .into_owned()
                },
            );
            unit.program.restore_positions(&src);
            self.sources.push(Source::shared(file, src));
        }
        self.via = via;
        let chars = self.sources[0].text.chars().count();
        let library = self.attach(&graph, chars)?;
        self.linked(graph, chars, library)
    }
}

#[test]
fn archived_unused_imports_must_be_resolvable_module_paths() {
    let machine = || Execution::script(Options::default());
    let mut compiler = machine();
    compiler.options.modules.insert(
        "lib.vela".into(),
        r#"vela! 0.9; import {println} from "std:io"; export const x=1;"#.into(),
    );
    let data = compiler
        .compile(
            Output::PROGRAM,
            "vela! 0.9; import {x} from lib; export function main(){}",
        )
        .unwrap();
    let text = std::str::from_utf8(&data).unwrap();
    machine().load_program(text).unwrap();
    let (mut archive, _) = decode::<Json>(text, MAGIC, 1 << 20).unwrap();
    for path in ["./lib.mjs", "npm:lib", "npm:lib/sub.vela"] {
        archive["graph"]["units"][1]["program"]["imports"][0]["path"] = path.into();
        let bytes = machine().encode(MAGIC, &archive).unwrap();
        let err = machine()
            .load_program(std::str::from_utf8(&bytes).unwrap())
            .err()
            .unwrap();
        assert_eq!(err.code, "E_PROGRAM");
    }
}
