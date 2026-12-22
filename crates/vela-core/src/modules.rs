//! Resolve and validate the complete static module graph before running any
//! initializer. File access is a capability supplied by the caller.
use crate::{
    syntax::{self, Import, Program, StmtKind},
    *,
};
use std::collections::HashMap;
use std::{
    fs,
    io::Read,
    path::{Component, Path},
};
pub(crate) fn declaration(stmt: &syntax::Stmt) -> bool {
    matches!(
        stmt.kind,
        StmtKind::Declare { mutable: false, .. } | StmtKind::Function { .. }
    )
}
fn normalize(parent: &str, spec: &str, at: usize) -> Result<String> {
    let mut out = Path::new(parent)
        .parent()
        .unwrap_or(Path::new(""))
        .to_path_buf();
    if !(spec.starts_with("./") || spec.starts_with("../"))
        || spec.contains(['\\', ':'])
        || spec.chars().any(char::is_control)
    {
        return Err(Error::new(
            at,
            "E_IMPORT_PATH",
            "Expected a relative project path such as \"./lib.vela\"",
        ));
    }
    for part in Path::new(spec).components() {
        match part {
            Component::Normal(k) => out.push(k),
            Component::CurDir => {}
            Component::ParentDir if out.pop() => {}
            _ => {
                return Err(Error::new(
                    at,
                    "E_IMPORT_PATH",
                    format!("Module path '{spec}' is outside the project directory"),
                ))
            }
        }
    }
    Ok(out.to_string_lossy().replace('\\', "/"))
}
struct Unit {
    program: Program,
    imports: Vec<(String, usize, String)>,
    builtins: Vec<(String, Value)>,
    depth: usize,
}
impl Unit {
    fn new(program: Program) -> Self {
        Self {
            program,
            imports: vec![],
            builtins: vec![],
            depth: 0,
        }
    }
}
struct Graph {
    units: Vec<Unit>,
    index: HashMap<String, usize>,
    order: Vec<usize>,
    active: Vec<usize>,
    js: Vec<(usize, Import)>,
}
impl Graph {
    fn visit(&mut self, vm: &mut Vm, file: usize) -> Result<()> {
        self.active.push(file);
        vm.file = file;
        let mut depth = 0;
        for imp in self.units[file].program.imports.clone() {
            let at = imp.at;
            vm.charge(at, 1 + imp.names.len(), 96 * imp.names.len())?;
            let spec = imp.path.as_str();
            if spec.starts_with("std:") {
                let exports = match spec {
                    "std:audio" => audio::EXPORTS,
                    "std:3d" => model::EXPORTS,
                    "std:image" => &["read"],
                    _ => {
                        return Err(Error::new(
                            at,
                            "E_IMPORT_NOT_FOUND",
                            format!("Unknown standard module '{spec}'"),
                        ))
                    }
                };
                for (name, alias, pos) in imp.names {
                    if !exports.contains(&name.as_str()) {
                        return Err(Error::new(
                            pos,
                            "E_EXPORT",
                            format!("{spec} does not export {name}"),
                        ));
                    }
                    // Both standard modules export read. Keep their native identities
                    // distinct even when the caller aliases or passes them as values.
                    let name = if spec == "std:image" {
                        format!("image.{name}")
                    } else {
                        name
                    };
                    self.units[file].builtins.push((alias, Value::Native(name)))
                }
                continue;
            }
            if self.active.len() > vm.limits.module_depth {
                return Err(vm.exceeded(at, "module_depth", self.active.len()));
            }
            if spec.starts_with("npm:") || [".mjs", ".js", ".cjs"].iter().any(|s| spec.ends_with(s))
            {
                vm.prepare_js(file, &imp)?;
                self.js.push((file, imp));
                depth = depth.max(1);
                continue;
            }
            if vm.options.module_root.is_none()
                && !vm.options.modules_enabled
                && vm.options.modules.is_empty()
            {
                return Err(Error::new(
                    at,
                    "E_IMPORT_DISABLED",
                    "Provide a modules mapping or specify the project directory to load modules",
                ));
            }
            if !spec.ends_with(".vela") {
                return Err(Error::new(
                    at,
                    "E_IMPORT_PATH",
                    "Expected a relative module path such as \"./lib.vela\"",
                ));
            }
            let (key, path) = if vm.options.module_root.is_some() {
                let (k, p) = vm.resolve_file(file, spec, at)?;
                if !k.ends_with(".vela") {
                    return Err(Error::new(
                        at,
                        "E_IMPORT_PATH",
                        "Expected a .vela source file",
                    ));
                }
                (k, Some(p))
            } else {
                (normalize(&vm.sources[file].name, spec, at)?, None)
            };
            let dep = if let Some(&i) = self.index.get(&key) {
                i
            } else {
                let n = self.units.len() + vm.js_modules.len();
                if n > vm.limits.modules {
                    return Err(vm.exceeded(at, "modules", n));
                }
                let missing = || {
                    Error::new(
                        at,
                        "E_IMPORT_NOT_FOUND",
                        format!("Module '{key}' not found"),
                    )
                };
                let text = if let Some(path) = path {
                    let mut data = Vec::new();
                    let limit = vm
                        .limits
                        .source_bytes
                        .saturating_sub(vm.source_bytes)
                        .saturating_add(1);
                    fs::File::open(&path)
                        .and_then(|f| f.take(limit as u64).read_to_end(&mut data))
                        .map_err(|_| missing())?;
                    if data.len() >= limit {
                        return Err(vm.exceeded(at, "source_bytes", vm.source_bytes + data.len()));
                    }
                    String::from_utf8(data).map_err(|_| {
                        Error::new(at, "E_IMPORT", format!("Module '{key}' must use UTF-8"))
                    })?
                } else {
                    vm.options.modules.get(&key).cloned().ok_or_else(missing)?
                };
                vm.source_bytes += text.len();
                if vm.source_bytes > vm.limits.source_bytes {
                    return Err(vm.exceeded(at, "source_bytes", vm.source_bytes));
                }
                vm.charge(at, 1, 4 * text.chars().count())?;
                let i = self.units.len();
                vm.file = i;
                let name = vm
                    .options
                    .module_root
                    .as_ref()
                    .map(|root| {
                        dunce::simplified(&root.join(&key))
                            .to_string_lossy()
                            .into_owned()
                    })
                    .unwrap_or_else(|| key.clone());
                vm.sources.push(Source::new(name, text));
                vm.via.push(Some((file, at)));
                let mut program = syntax::parse(&vm.sources[i].text)?;
                if !program.contracts.params.is_empty()
                    || program
                        .contracts
                        .claims
                        .iter()
                        .any(|c| c.scope != syntax::Scope::Ideal)
                {
                    return Err(Error::new(
                        0,
                        "E_MODULE",
                        "Libraries may declare only !verify ideal contracts",
                    ));
                }
                vm.install_annotations(i, &mut program);
                if let Some(bad) = program.block.code.iter().find(|s| !declaration(s)) {
                    return Err(Error::new(bad.at,"E_MODULE","Only imports and const, function or macro declarations are allowed at library scope. Place graphics and audio inside a macro"));
                }
                self.index.insert(key.clone(), i);
                self.units.push(Unit::new(program));
                i
            };
            if let Some(i) = self.active.iter().position(|&n| n == dep) {
                let mut cycle: Vec<_> = self.active[i..]
                    .iter()
                    .map(|&n| vm.sources[n].name.as_str())
                    .collect();
                cycle.push(&key);
                return Err(Error::new(
                    at,
                    "E_IMPORT_CYCLE",
                    format!("Circular import detected ({})", cycle.join(" → ")),
                ));
            }
            if self.units[dep].depth == 0 {
                stacker::maybe_grow(131072, 2097152, || self.visit(vm, dep))?;
                vm.file = file;
            }
            let h = self.units[dep].depth + self.active.len() - 1;
            if h > vm.limits.module_depth {
                return Err(vm.exceeded(at, "module_depth", h));
            }
            depth = depth.max(self.units[dep].depth);
            for (name, alias, pos) in imp.names {
                if !self.units[dep].program.exports.contains(&name) {
                    return Err(Error::new(
                        pos,
                        "E_EXPORT",
                        format!("{key} does not export {name}"),
                    ));
                }
                self.units[file].imports.push((alias, dep, name));
            }
        }
        self.units[file].depth = depth + 1;
        self.order.push(file);
        self.active.pop();
        Ok(())
    }
}
impl Vm {
    pub(crate) fn project_path(&self, file: usize) -> Result<String> {
        let p = Path::new(&self.sources[file].name);
        let Some(root) = self.options.module_root.as_ref() else {
            return Ok(self.sources[file].name.clone());
        };
        let canonical;
        let p = if file == 0 && p.is_relative() && p.is_file() {
            canonical = p
                .canonicalize()
                .map_err(|_| Error::new(0, "E_IMPORT_PATH", "Cannot resolve source file"))?;
            canonical.as_path()
        } else {
            p
        };
        let rel = if p.is_absolute() {
            // Windows canonicalization adds a verbatim prefix. Python and
            // CLI source names can use the ordinary drive path, even for an
            // in-memory entry that does not exist on disk.
            p.strip_prefix(root)
                .or_else(|_| p.strip_prefix(dunce::simplified(root)))
                .map_err(|_| {
                    Error::new(
                        0,
                        "E_IMPORT_PATH",
                        "Module path is outside the project directory",
                    )
                })?
        } else {
            p
        };
        Ok(rel.to_string_lossy().replace('\\', "/"))
    }
    pub(crate) fn resolve_file(
        &self,
        file: usize,
        spec: &str,
        at: usize,
    ) -> Result<(String, PathBuf)> {
        let root = self.options.module_root.as_ref().ok_or_else(|| {
            Error::new(
                at,
                "E_IMPORT_DISABLED",
                "File access requires a project directory",
            )
        })?;
        let relative = normalize(&self.project_path(file)?, spec, at)?;
        let path = root.join(&relative).canonicalize().map_err(|_| {
            Error::new(
                at,
                "E_IMPORT_NOT_FOUND",
                format!("Module '{relative}' not found"),
            )
        })?;
        let confined = path.strip_prefix(root).map_err(|_| {
            Error::new(
                at,
                "E_IMPORT_PATH",
                "Module path is outside the project directory",
            )
        })?;
        if !path.is_file() {
            return Err(Error::new(
                at,
                "E_IMPORT_NOT_FOUND",
                "Expected a regular file",
            ));
        }
        if self.options.outputs.iter().any(|o| {
            o == &path
                || same_file::is_same_file(o, &path).unwrap_or(false)
                || o.starts_with(&path)
                || o.canonicalize().is_ok_and(|p| p == path)
        }) {
            return Err(Error::new(
                at,
                "E_IMPORT_PATH",
                "Module path conflicts with an output file",
            ));
        }
        let key = confined
            .to_str()
            .ok_or_else(|| Error::new(at, "E_IMPORT_PATH", "Project paths must be valid Unicode"))?
            .replace('\\', "/");
        Ok((key, path))
    }
    pub(crate) fn run_project(&mut self, program: Program, library: bool) -> Result<()> {
        let mut graph = Graph {
            units: vec![Unit::new(program)],
            index: HashMap::new(),
            active: vec![],
            order: vec![],
            js: vec![],
        };
        if !graph.units[0].program.imports.is_empty() {
            graph.index.insert(self.project_path(0)?, 0);
        }
        graph.visit(self, 0)?;
        self.module_depth = graph.units[0].depth - 1;
        for (file, imp) in graph.js {
            self.file = file;
            graph.units[file].builtins.extend(self.js_link(file, &imp)?);
        }
        self.file = 0;
        self.event("syntax", "", 0);
        let mut envs: Vec<Option<Env>> = vec![None; graph.units.len()];
        let needs_proofs = self.verification.needs_ideal()
            || graph
                .units
                .iter()
                .any(|unit| !unit.program.contracts.claims.is_empty());
        if needs_proofs {
            self.verification
                .analyze_writes(graph.units.iter().map(|u| &u.program));
        }
        for i in graph.order {
            self.file = i;
            self.initializing_module = i != 0 || library;
            let unit = &graph.units[i];
            let b = &unit.program.block;
            let env = self.scope(b, &self.globals.clone())?;
            if i == 0 {
                for (k, v) in &self.verification.inputs {
                    env.define(k, Value::Num(*v), false);
                }
            }
            for (k, v) in &unit.builtins {
                env.define(k, v.clone(), false);
            }
            for (alias, dep, k) in &unit.imports {
                let source = envs[*dep].as_ref().unwrap();
                env.define(alias, source.get(k, 0)?, false);
            }
            if !matches!(self.run_block(b, &env, true)?, Flow::Next) {
                return Err(Error::new(
                    0,
                    "E_CONTROL_FLOW",
                    "Invalid control flow at top level",
                ));
            }
            if i != 0 {
                self.event("module", &self.sources[i].name.clone(), 0);
            }
            self.component(i, &unit.program, &unit.imports, needs_proofs)?;
            if i == 0 {
                self.capture_contracts(&unit.program, &env);
            }
            envs[i] = Some(env);
        }
        self.initializing_module = false;
        Ok(())
    }
}
