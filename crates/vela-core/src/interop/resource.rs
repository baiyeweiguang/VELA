//! Project files share import confinement, output exclusions and read budgets.
use crate::{Error, Execution, Result, Value};
use sha2::{Digest, Sha256};
use std::{io::Read, sync::Arc};

pub(crate) struct Resource {
    pub path: String,
    pub data: Arc<Vec<u8>>,
    digest: String,
}
impl Resource {
    pub fn record(
        &self,
        entries: &mut Vec<crate::Json>,
        at: usize,
        code: &str,
        kind: &str,
        mut info: crate::Json,
    ) -> Result<()> {
        if let Some(prev) = entries.iter().find(|r| r["path"] == self.path) {
            if prev["sha256"] != self.digest {
                return Err(Error::new(
                    at,
                    code,
                    format!("{kind} changed during compilation ('{}')", self.path),
                ));
            }
        } else {
            info["path"] = self.path.clone().into();
            info["sha256"] = self.digest.clone().into();
            info["size"] = self.data.len().into();
            entries.push(info);
        }
        Ok(())
    }
}

impl Execution {
    pub(crate) fn resource_path<'a>(
        &self,
        args: &'a [Value],
        at: usize,
        kind: &str,
        path_code: &'static str,
        disabled: &'static str,
    ) -> Result<&'a String> {
        let [arg] = args else {
            return Err(Error::new(
                at,
                "E_TYPE",
                format!("read() expects one {kind} path"),
            ));
        };
        if let Value::Units(_) = arg {
            return Err(Error::new(
                at,
                path_code,
                format!("Invalid Unicode in {kind} path"),
            ));
        }
        let Value::Str(path) = arg else {
            return Err(Error::new(
                at,
                "E_TYPE",
                format!("read() expects a {kind} path string"),
            ));
        };
        if self.target == crate::Target::Script {
            return Err(Error::new(
                at,
                disabled,
                format!("Scripts cannot read {kind} files"),
            ));
        }
        if self.options.module_root.is_none() {
            return Err(Error::new(
                at,
                disabled,
                format!("{kind} reads require file imports and a project directory"),
            ));
        }
        Ok(path)
    }

    pub(crate) fn read_resource(
        &mut self,
        args: &[Value],
        at: usize,
        kind: &str,
        path_code: &'static str,
        disabled: &'static str,
    ) -> Result<Arc<Resource>> {
        let path = self.resource_path(args, at, kind, path_code, disabled)?;
        self.budget
            .charge(at, 1 + path.chars().count() / 64, 4 * path.chars().count())?;
        if self.binding.bound() {
            let frozen = self
                .binding
                .resources
                .get(&(self.file, path.clone()))
                .cloned()
                .ok_or_else(|| {
                    Error::new(
                        at,
                        "E_STAGE_EFFECT",
                        format!("Cannot open a new {kind} resource during observation ('{path}')"),
                    )
                })?;
            let n = frozen.data.len();
            self.budget.charge(at, 1 + n / 64, n.saturating_add(256))?;
            return Ok(frozen);
        }
        let (key, file) = self.resolve_file(self.file, path, at).map_err(|e| {
            let msg = if e.code == "E_IMPORT_NOT_FOUND" {
                format!("Expected a regular {kind} file at '{path}'")
            } else {
                format!("Expected a relative {kind} path inside the project, distinct from output files ('{path}')")
            };
            Error::new(at, path_code, msg)
        })?;
        let io_error = |_| Error::new(at, path_code, format!("Cannot read {kind} '{path}'"));
        let size = usize::try_from(file.metadata().map_err(io_error)?.len()).unwrap_or(usize::MAX);
        if size > self.budget.limits.export_bytes {
            return Err(self.budget.exceeded(at, "export_bytes", size));
        }
        self.budget
            .charge(at, 1 + size / 64, size.saturating_add(256))?;
        let mut data = Vec::new();
        std::fs::File::open(file)
            .map_err(io_error)?
            .take((size as u64).saturating_add(1))
            .read_to_end(&mut data)
            .map_err(io_error)?;
        if data.len() != size {
            return Err(Error::new(
                at,
                path_code,
                format!("{kind} changed while reading '{path}'"),
            ));
        }
        let resource = Arc::new(Resource {
            path: key,
            digest: format!("{:x}", Sha256::digest(&data)),
            data: data.into(),
        });
        if self.target == crate::Target::Scene
            && (self.reads_time() || self.binding.facts.inputs.viewport())
        {
            self.binding
                .resources
                .insert((self.file, path.clone()), resource.clone());
        }
        Ok(resource)
    }
}
