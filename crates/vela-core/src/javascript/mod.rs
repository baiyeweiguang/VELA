//! Only explicitly enabled imports reach this worker. The embedded program
//! never interprets VELA source, and its stdout/stderr are not protocol pipes.
mod codec;
mod worker;

use crate::{syntax::Import, Error, Result, Value, Vm};
use serde_json::{json, Value as Json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

fn error(at: usize, message: impl Into<String>) -> Error {
    Error::new(at, "E_NODE", message)
}

pub struct Bridge {
    worker: worker::Worker,
    names: HashMap<String, String>,
}
impl Bridge {
    fn start(executable: &Path, at: usize) -> Result<Self> {
        let worker = worker::Worker::start(executable)
            .map_err(|e| error(at, format!("Cannot start Node.js: {e}")))?;
        Ok(Self {
            worker,
            names: HashMap::new(),
        })
    }
    fn request(
        &mut self,
        vm: &mut Vm,
        at: usize,
        request: &Json,
        binary: &[u8],
    ) -> Result<(Json, Vec<u8>)> {
        vm.charge(at, 1, 0)?;
        let bytes = codec::metadata(vm, at, request)?;
        self.worker.exchange(vm, at, &bytes, binary)
    }
}

fn label(mut err: Error, label: &str) -> Error {
    if err.code == "E_NODE" {
        err.message = format!("{label}: {}", err.message);
    }
    err
}

fn same_name(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

impl Vm {
    fn js_parent(&self, file: usize, at: usize) -> Result<(String, String)> {
        let root = self.options.module_root.as_ref().ok_or_else(|| {
            if !self.options.modules_enabled && self.options.modules.is_empty() {
                Error::new(
                    at,
                    "E_IMPORT_DISABLED",
                    "JavaScript imports require file imports and a project directory",
                )
            } else {
                Error::new(
                    at,
                    "E_IMPORT_PATH",
                    "Virtual projects support only .vela module paths",
                )
            }
        })?;
        let path = root.join(&self.sources[file].name);
        let relative = path.strip_prefix(root).map_err(|_| {
            Error::new(
                at,
                "E_IMPORT_PATH",
                "Module path is outside the project directory",
            )
        })?;
        Ok((
            relative.to_string_lossy().replace('\\', "/"),
            path.to_string_lossy().into_owned(),
        ))
    }

    pub(crate) fn prepare_js(&mut self, file: usize, imp: &Import) -> Result<()> {
        let at = imp.at;
        let (parent, _) = self.js_parent(file, at)?;
        let node = self.options.node.as_ref().ok_or_else(|| {
            error(
                at,
                "Trusted JavaScript imports require --node /absolute/path/to/node",
            )
        })?;
        if !node.is_absolute() {
            return Err(error(
                at,
                "An absolute path to the Node.js executable is required",
            ));
        }
        if cfg!(windows)
            && node
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("bat") || s.eq_ignore_ascii_case("cmd"))
        {
            return Err(error(
                at,
                "Node.js must be an executable, not a batch script",
            ));
        }
        let package = imp.path.starts_with("npm:");
        let (key, local) = if package {
            (imp.path.clone(), None)
        } else {
            let (key, path) = self.resolve_file(file, &imp.path, at)?;
            if ![".js", ".mjs", ".cjs"].iter().any(|ext| key.ends_with(ext)) {
                return Err(Error::new(
                    at,
                    "E_IMPORT_PATH",
                    format!("Invalid JS module path '{}'", imp.path),
                ));
            }
            (key, Some(path))
        };
        if self.js_modules.iter().any(|m| {
            m["path"].as_str().is_some_and(|s| same_name(s, &key))
                && (!package || m["from"].as_str().is_some_and(|s| same_name(s, &parent)))
        }) {
            return Ok(());
        }
        let count = self.sources.len() + self.js_modules.len();
        if count > self.limits.modules {
            return Err(self.exceeded(at, "modules", count));
        }
        let meta = if let Some(path) = local {
            let remaining = self.limits.source_bytes.saturating_sub(self.source_bytes);
            let mut bytes = vec![];
            std::fs::File::open(path)
                .and_then(|f| {
                    f.take(remaining.saturating_add(1) as u64)
                        .read_to_end(&mut bytes)
                })
                .map_err(|_| {
                    Error::new(
                        at,
                        "E_IMPORT_NOT_FOUND",
                        format!("Cannot read module '{key}'"),
                    )
                })?;
            self.source_bytes += bytes.len();
            if self.source_bytes > self.limits.source_bytes {
                return Err(self.exceeded(at, "source_bytes", self.source_bytes));
            }
            self.charge(at, 1 + bytes.len() / 64, bytes.len())?;
            json!({"path":key,"sha256":format!("{:x}",Sha256::digest(&bytes)),"size":bytes.len()})
        } else {
            json!({"path":key,"from":parent})
        };
        self.js_modules.push(meta);
        Ok(())
    }

    pub(crate) fn js_link(&mut self, file: usize, imp: &Import) -> Result<Vec<(String, Value)>> {
        let at = imp.at;
        let (_, parent) = self.js_parent(file, at)?;
        let spec = if imp.path.starts_with("npm:") {
            imp.path.clone()
        } else {
            self.resolve_file(file, &imp.path, at)?
                .1
                .to_string_lossy()
                .into_owned()
        };
        let names = imp
            .names
            .iter()
            .map(|(name, _, _)| name)
            .collect::<Vec<_>>();
        let request = json!({"op":"link","spec":spec,"parent":parent,"names":names});
        let mut bridge = match self.bridge.take() {
            Some(b) => b,
            None => {
                let path = self
                    .options
                    .node
                    .as_deref()
                    .filter(|p| p.is_absolute())
                    .ok_or_else(|| {
                        error(at, "An absolute path to the Node.js executable is required")
                    })?;
                Bridge::start(path, at)?
            }
        };
        let (response, binary) = bridge
            .request(self, at, &request, &[])
            .map_err(|e| label(e, &format!("Node.js import {spec}")))?;
        let tokens = response
            .as_array()
            .filter(|ids| ids.len() == names.len() && binary.is_empty())
            .ok_or_else(|| error(at, "Invalid Node.js export list"))?;
        let mut out = Vec::new();
        for ((name, local, _), token) in imp.names.iter().zip(tokens) {
            let id = token
                .as_str()
                .ok_or_else(|| error(at, "Invalid Node.js export token"))?;
            bridge.names.insert(id.into(), format!("{spec} ({name})"));
            out.push((local.clone(), Value::Native(format!("js.{id}"))));
        }
        self.bridge = Some(bridge);
        Ok(out)
    }

    pub(crate) fn js_call(&mut self, name: &str, args: Vec<Value>, at: usize) -> Result<Value> {
        let mut bridge = self
            .bridge
            .take()
            .ok_or_else(|| error(at, "Node.js bridge is closed"))?;
        let id = name.strip_prefix("js.").unwrap_or(name);
        let context = format!(
            "Node.js call {}",
            bridge
                .names
                .get(id)
                .map_or("unknown function", String::as_str)
        );
        let (values, binary) = codec::encode(self, at, &args).map_err(|e| label(e, &context))?;
        let mut request = json!({"op":"call","id":id});
        request["args"] = Json::Array(values);
        let (value, raw) = bridge
            .request(self, at, &request, &binary)
            .map_err(|e| label(e, &context))?;
        let result = codec::decode(self, at, &value, &raw).map_err(|e| label(e, &context))?;
        self.bridge = Some(bridge);
        Ok(result)
    }
}
