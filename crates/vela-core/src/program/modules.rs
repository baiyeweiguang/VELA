//! Resolve and validate the complete static module graph before running any
//! initializer. File access is a capability supplied by the caller.
use crate::{
    frontend::{self, Import, SourceCache},
    ir::{Program, StmtKind},
    *,
};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::Read,
    path::{Component, Path},
    sync::Arc,
};
pub(crate) fn declaration(stmt: &ir::Stmt) -> bool {
    matches!(
        stmt.kind,
        StmtKind::Declare { mutable: false, .. } | StmtKind::Function { .. }
    )
}
pub(super) fn normalize(parent: &str, spec: &str, at: usize) -> Result<String> {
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
#[derive(Serialize, Deserialize)]
pub(crate) struct Unit {
    pub(crate) program: Program,
    pub(crate) imports: Vec<(String, usize, String)>,
    pub(super) builtins: Vec<(String, String)>,
    pub(crate) depth: usize,
}
impl Import {
    pub(crate) fn namespace(&self) -> Option<&str> {
        match self.names.as_slice() {
            [(star, alias, _)] if star == "*" => Some(alias),
            _ => None,
        }
    }
    // Unit imports stay symbolic until link. Qualified names cannot collide
    // with a lexical identifier. Reuse normal export and provenance checks.
    fn expand<'a>(
        &mut self,
        exports: impl Iterator<Item = &'a str>,
        vm: &mut Execution,
        graph: &mut Graph,
        file: usize,
    ) -> Result<()> {
        let Some(alias) = self.namespace() else {
            return Ok(());
        };
        let mut names = Vec::new();
        let mut bytes = 0usize;
        for member in exports {
            let size = 96 + alias.len() + 2 * member.len();
            vm.budget.charge(self.at, 1, size)?;
            bytes += size;
            names.push((member.to_owned(), format!("{alias}.{member}"), self.at));
        }
        graph.charges.push((file, self.at, names.len(), bytes));
        self.names = names;
        Ok(())
    }
    fn charge(&self) -> (usize, usize) {
        (1 + self.names.len(), 96 * self.names.len())
    }
}

impl Unit {
    pub(super) fn namespaces<T: Default>(&self) -> BTreeMap<&str, T> {
        self.program
            .imports
            .iter()
            .filter_map(Import::namespace)
            .map(|name| (name, T::default()))
            .collect()
    }
    fn new(program: Program) -> Self {
        Self {
            program,
            imports: vec![],
            builtins: vec![],
            depth: 0,
        }
    }
}
#[derive(Serialize, Deserialize, Default)]
pub(crate) struct Graph {
    // A separately linked graph already carries project-relative source names.
    #[serde(skip)]
    pub(super) relative_names: bool,
    pub(crate) units: Vec<Unit>,
    pub(crate) order: Vec<usize>,
    // Costs of the import walk in source order, including module allocation.
    pub(crate) charges: Vec<(usize, usize, usize, usize)>,
}

/// The two inputs share symbol resolution, graph numbering, validation and
/// logical charges. A compiled link has no filesystem or frontend fallback.
pub(super) enum Inputs<'a> {
    Source(&'a mut SourceCache),
    Compiled(BTreeMap<String, (Arc<str>, Program)>),
}

impl Inputs<'_> {
    fn resolve(
        &self,
        vm: &Execution,
        file: usize,
        spec: &str,
        at: usize,
    ) -> Result<(String, Option<PathBuf>)> {
        if matches!(self, Self::Source(_))
            && vm.options.module_root.is_none()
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
        if matches!(self, Self::Source(_)) && vm.options.module_root.is_some() {
            let (key, path) = vm.resolve_file(file, spec, at)?;
            if !key.ends_with(".vela") {
                return Err(Error::new(
                    at,
                    "E_IMPORT_PATH",
                    "Expected a .vela source file",
                ));
            }
            return Ok((key, Some(path)));
        }
        Ok((normalize(&vm.sources[file].name, spec, at)?, None))
    }

    fn load(
        &mut self,
        vm: &mut Execution,
        key: &str,
        path: Option<PathBuf>,
        at: usize,
        linker: &mut Linker,
        siblings: &[Import],
    ) -> Result<(Program, usize)> {
        let register = |vm: &mut Execution, source: Source| -> Result<usize> {
            vm.source_bytes += source.text.len();
            if vm.source_bytes > vm.budget.limits.source_bytes {
                return Err(vm.budget.exceeded(at, "source_bytes", vm.source_bytes));
            }
            let bytes = 4 * source.text.chars().count();
            vm.budget.charge(at, 1, bytes)?;
            vm.via.push(Some((vm.file, at)));
            vm.file = vm.sources.len();
            vm.sources.push(source);
            Ok(bytes)
        };
        match self {
            Self::Compiled(units) => {
                let (text, program) = units.remove(key).ok_or_else(|| missing(key, at))?;
                let bytes = register(vm, Source::shared(key.to_owned(), text))?;
                Ok((program, bytes))
            }
            Self::Source(cache) => {
                let remaining = vm.budget.limits.source_bytes - vm.source_bytes;
                if let Some(job) = linker.pending.get(key) {
                    // A deeper import may consume the budget before this edge.
                    // Mirror the bounded file read, including its first excess byte.
                    if path.is_some() && job.src.text.len() > remaining {
                        return Err(vm.budget.exceeded(
                            at,
                            "source_bytes",
                            vm.source_bytes + remaining + 1,
                        ));
                    }
                    let bytes = register(vm, job.src.clone())?;
                    let program = job.join(cache, &mut vm.binding.stats)?;
                    linker.pending.remove(key);
                    return Ok((program, bytes));
                }
                let parent = vm.file;
                let source = cache.read(vm, key, path, at, remaining)?;
                let bytes = register(vm, source)?;
                linker.prefetch(vm, cache, parent, key, siblings);
                let program = cache.lower(&vm.sources[vm.file], &mut vm.binding.stats)?;
                Ok((program, bytes))
            }
        }
    }
}

fn missing(key: &str, at: usize) -> Error {
    Error::new(
        at,
        "E_IMPORT_NOT_FOUND",
        format!("Module '{key}' not found"),
    )
}

impl SourceCache {
    fn read(
        &self,
        vm: &Execution,
        key: &str,
        path: Option<PathBuf>,
        at: usize,
        remaining: usize,
    ) -> Result<Source> {
        let text = if let Some(path) = path {
            let mut data = Vec::new();
            let limit = remaining.saturating_add(1);
            fs::File::open(&path)
                .and_then(|f| f.take(limit as u64).read_to_end(&mut data))
                .map_err(|_| missing(key, at))?;
            if data.len() >= limit {
                return Err(vm
                    .budget
                    .exceeded(at, "source_bytes", vm.source_bytes + data.len()));
            }
            String::from_utf8(data)
                .map_err(|_| Error::new(at, "E_IMPORT", format!("Module '{key}' must use UTF-8")))?
                .into()
        } else {
            self.files
                .get(key)
                .cloned()
                .or_else(|| vm.options.modules.get(key).map(|s| s.as_str().into()))
                .ok_or_else(|| missing(key, at))?
        };
        let name = vm.options.module_root.as_ref().map_or_else(
            || key.to_owned(),
            |root| {
                dunce::simplified(&root.join(key))
                    .to_string_lossy()
                    .into_owned()
            },
        );

        Ok(Source::shared(name, text))
    }
}

#[derive(Default)]
struct Linker {
    jobs: usize,
    pending: HashMap<String, Arc<frontend::Lowering>>,
    index: HashMap<String, usize>,
    active: Vec<usize>,
    graph: Graph,
}
impl Drop for Linker {
    fn drop(&mut self) {
        for job in self.pending.values() {
            job.cancel();
        }
    }
}
impl Linker {
    // Look only at a bounded window of siblings. No worker resolves paths,
    // mutates the graph, invokes host callbacks or publishes a cache entry.
    fn prefetch(
        &mut self,
        vm: &Execution,
        cache: &mut SourceCache,
        parent: usize,
        key: &str,
        siblings: &[Import],
    ) {
        const MIN_BYTES: usize = 4096;
        let src = &vm.sources[vm.file];
        if siblings.is_empty()
            || vm.options.jobs == 1
            || src.text.len() < MIN_BYTES
            // A host poll can change disk inputs between import charges.
            || (vm.options.module_root.is_some() && vm.budget.cancel.is_some())
            || !cache.needs_lowering(src)
        {
            return;
        }
        if self.jobs == 0 {
            self.jobs = cache.workers(vm.options.jobs);
        }
        let pending = &mut self.pending;
        let limits = &vm.budget.limits;
        let mut remaining = limits.source_bytes - vm.source_bytes;
        let mut allocation = limits.allocation - vm.budget.allocated;
        let mut steps = limits.steps - vm.budget.steps;
        for job in pending.values() {
            remaining = remaining.saturating_sub(job.src.text.len());
            allocation = allocation.saturating_sub(job.src.text.len().saturating_mul(4));
        }
        for imp in siblings.iter().take(self.jobs - 1) {
            let (cost, size) = imp.charge();
            if pending.len() >= self.jobs - 1
                || vm.sources.len() + pending.len() > limits.modules
                || steps <= cost
            {
                break;
            }
            steps -= cost;
            allocation = allocation.saturating_sub(size);
            let allowance = remaining.min(allocation / 4);
            if allowance < MIN_BYTES {
                break;
            }
            if imp.path.starts_with("std:") {
                continue;
            }
            let Ok((next, path)) = Inputs::Source(cache).resolve(vm, parent, &imp.path, imp.at)
            else {
                break;
            };
            if next == key || self.index.contains_key(&next) || pending.contains_key(&next) {
                continue;
            }
            if path.is_none()
                && vm
                    .options
                    .modules
                    .get(&next)
                    .is_some_and(|s| s.len() > allowance)
            {
                break;
            }
            let Ok(source) = cache.read(vm, &next, path, imp.at, allowance) else {
                break;
            };
            let len = source.text.len();
            if len > allowance {
                break;
            }
            remaining -= len;
            allocation -= 4 * len;
            steps -= 1;
            if len >= MIN_BYTES && cache.needs_lowering(&source) {
                pending.insert(next, cache.schedule(source, pending.len() + 1));
            }
        }
    }

    fn visit(&mut self, vm: &mut Execution, inputs: &mut Inputs<'_>, file: usize) -> Result<()> {
        self.active.push(file);
        vm.file = file;
        let mut depth = 0;
        let mut imports = self.graph.units[file].program.imports.clone().into_iter();
        while let Some(mut imp) = imports.next() {
            let at = imp.at;
            let (steps, bytes) = imp.charge();
            self.graph.charges.push((file, at, steps, bytes));
            vm.budget.charge(at, steps, bytes)?;
            let spec = imp.path.as_str();
            if spec.starts_with("std:") {
                let exports = vela_stdlib::exports(spec).ok_or_else(|| {
                    Error::new(
                        at,
                        "E_IMPORT_NOT_FOUND",
                        format!("Unknown standard module '{spec}'"),
                    )
                })?;
                imp.expand(exports.iter().copied(), vm, &mut self.graph, file)?;
                for (name, alias, pos) in imp.names {
                    if !exports.contains(&name.as_str()) {
                        return Err(Error::new(
                            pos,
                            "E_EXPORT",
                            format!("{} does not export {name}", imp.path),
                        ));
                    }
                    // Both standard modules export read. Keep their native identities
                    // distinct even when the caller aliases or passes them as values.
                    let name = if imp.path == "std:image" {
                        format!("image.{name}")
                    } else {
                        name
                    };
                    self.graph.units[file].builtins.push((alias, name))
                }
                continue;
            }
            if self.active.len() > vm.budget.limits.module_depth {
                return Err(vm.budget.exceeded(at, "module_depth", self.active.len()));
            }
            let (key, path) = inputs.resolve(vm, file, spec, at)?;
            let dep = if let Some(&i) = self.index.get(&key) {
                i
            } else {
                let n = self.graph.units.len();
                if n > vm.budget.limits.modules {
                    return Err(vm.budget.exceeded(at, "modules", n));
                }
                let i = self.graph.units.len();
                let (program, bytes) = inputs.load(vm, &key, path, at, self, imports.as_slice())?;
                self.graph.charges.push((file, at, 1, bytes));
                if !program.contracts.params.is_empty()
                    || program
                        .contracts
                        .claims
                        .iter()
                        .any(|c| c.scope != frontend::Scope::Ideal)
                {
                    return Err(Error::new(
                        0,
                        "E_MODULE",
                        "Libraries may declare only verify! ideal contracts",
                    ));
                }
                vm.install_annotations(i, &program);
                if let Some(bad) = program.block.code.iter().find(|s| !declaration(s)) {
                    return Err(Error::new(bad.at,"E_MODULE","Only imports and const, function or macro declarations are allowed at library scope. Place graphics and audio inside a macro"));
                }
                self.index.insert(key.clone(), i);
                self.graph.units.push(Unit::new(program));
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
            if self.graph.units[dep].depth == 0 {
                stacker::maybe_grow(131072, 2097152, || self.visit(vm, inputs, dep))?;
                vm.file = file;
            }
            let h = self.graph.units[dep].depth + self.active.len() - 1;
            if h > vm.budget.limits.module_depth {
                return Err(vm.budget.exceeded(at, "module_depth", h));
            }
            depth = depth.max(self.graph.units[dep].depth);
            if imp.namespace().is_some() {
                let library = self.graph.units[dep].program.clone();
                let macros: std::collections::HashSet<_> = library
                    .block
                    .code
                    .iter()
                    .filter_map(|s| match &s.kind {
                        StmtKind::Function {
                            name,
                            is_macro: true,
                            ..
                        } => Some(name.as_str()),
                        _ => None,
                    })
                    .collect();
                imp.expand(
                    library
                        .exports
                        .iter()
                        .map(String::as_str)
                        .filter(|k| !macros.contains(k)),
                    vm,
                    &mut self.graph,
                    file,
                )?;
            }
            for (name, alias, pos) in imp.names {
                if !self.graph.units[dep].program.exports.contains(&name) {
                    return Err(Error::new(
                        pos,
                        "E_EXPORT",
                        format!("{key} does not export {name}"),
                    ));
                }
                self.graph.units[file].imports.push((alias, dep, name));
            }
        }
        self.graph.units[file].depth = depth + 1;
        self.graph.order.push(file);
        self.active.pop();
        Ok(())
    }
}
impl Execution {
    pub(crate) fn project_path(&self, file: usize) -> Result<String> {
        let p = Path::new(&self.sources[file].name);
        let Some(root) = self.options.module_root.as_ref() else {
            return Ok(self.sources[file].name.clone());
        };
        let canonical;
        // The root is canonical, but even an absolute CLI path may use
        // a symlinked directory (for example /tmp on macOS).
        let p = if file == 0 && !p.starts_with(root) && p.is_file() {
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
    pub(super) fn link_project(
        &mut self,
        program: Program,
        mut inputs: Inputs<'_>,
    ) -> Result<Graph> {
        let mut linker = Linker::default();
        if !program.imports.is_empty() {
            let key = match inputs {
                Inputs::Compiled(_) => self.sources[0].name.clone(),
                Inputs::Source(_) => self.project_path(0)?,
            };
            linker.index.insert(key, 0);
        }
        linker.graph.units.push(Unit::new(program));
        linker.visit(self, &mut inputs, 0)?;
        if let Inputs::Compiled(units) = inputs {
            linker.graph.relative_names = true;
            if let Some(name) = units.keys().next() {
                return Err(Error::new(
                    0,
                    "E_MODULE",
                    format!("Unit '{name}' is unreachable from the entry"),
                ));
            }
        }
        Ok(std::mem::take(&mut linker.graph))
    }

    pub(crate) fn run_project(&mut self, graph: &Graph, library: bool) -> Result<Env> {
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
        for &i in &graph.order {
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
            let mut namespaces = unit.namespaces::<indexmap::IndexMap<String, Value>>();
            let mut bind = |alias: &str, value| {
                if let Some((ns, name)) = alias.split_once('.') {
                    namespaces
                        .get_mut(ns)
                        .ok_or_else(|| Error::new(0, "E_PROGRAM", "Invalid module namespace"))?
                        .insert(name.to_owned(), value);
                } else {
                    env.define(alias, value, false);
                }
                Ok::<_, Error>(())
            };
            for (k, v) in &unit.builtins {
                bind(k, Value::Native(v.clone()))?;
            }
            for (alias, dep, k) in &unit.imports {
                let source = envs[*dep].as_ref().unwrap();
                bind(alias, source.get(k, 0)?)?;
            }
            for (name, members) in namespaces {
                self.budget.capacity(members.len(), 0, members.len())?;
                let value = Value::object(members);
                self.register_namespace(&value);
                env.define(name, value, false);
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
        Ok(envs[0].take().unwrap())
    }
}
