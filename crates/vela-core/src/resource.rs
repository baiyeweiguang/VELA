//! Project files share import confinement, output exclusions and read budgets.
use crate::{Error, Result, Value, Vm};
use std::io::Read;

impl Vm {
    pub(crate) fn read_resource(
        &mut self,
        args: &[Value],
        at: usize,
        kind: &str,
        path_code: &'static str,
        disabled: &'static str,
    ) -> Result<(String, Vec<u8>)> {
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
        if self.options.module_root.is_none() {
            return Err(Error::new(
                at,
                disabled,
                format!("{kind} reads require file imports and a project directory"),
            ));
        }
        self.charge(at, 1 + path.chars().count() / 64, 4 * path.chars().count())?;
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
        if size > self.limits.export_bytes {
            return Err(self.exceeded(at, "export_bytes", size));
        }
        self.charge(at, 1 + size / 64, size.saturating_add(256))?;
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
        Ok((key, data))
    }
}
