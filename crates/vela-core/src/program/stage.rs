//! Abstract evaluation of the linked program. Unlike a VM run this visits
//! both arms of dynamic decisions but never evaluates user values or effects.
//! An observation cannot turn a construction into an unbounded computation.
mod bounds;
mod expr;
mod flow;
mod heap;

use heap::Object;

use crate::{
    ir::{
        walk, Block, Body, Directive, Expr, ExprKind as E, Field, LoopKind, Op, Stmt, StmtKind as S,
    },
    Env, Error, Result,
};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, HashMap},
    ops::{BitOr, BitOrAssign},
};

/// Purity here is conservative. In particular local cells and iteration
/// variables cannot be memoized solely by source position.
#[derive(Default, Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Deps(u16);

impl Deps {
    const TIME: Self = Self(1);
    const STATE: Self = Self(2);
    const VIEWPORT: Self = Self(4);
    const LIBRARY: Self = Self(8);
    const PARAMS: Self = Self(16);
    const LOCAL: Self = Self(32);
    const WRITE: Self = Self(64);
    const EFFECT: Self = Self(128);
    // A fixed external call is still impure, but its previously recorded
    // result can be read during inspection without entering the host.
    const RECORDED: Self = Self(512);
    const ALL_EFFECTS: Self = Self(Self::EFFECT.0 | Self::RECORDED.0);
    // An audio invocation binds the same spelling to an independent sample.
    // Keep its provenance through arguments, aliases and helper return values.
    const SAMPLE_TIME: Self = Self(256);
    pub const UNKNOWN: Self = Self::LOCAL;
    const OBSERVATION: u16 =
        Self::TIME.0 | Self::SAMPLE_TIME.0 | Self::STATE.0 | Self::VIEWPORT.0 | Self::LIBRARY.0;
    pub fn dynamic(self) -> bool {
        self.0 & Self::OBSERVATION != 0
    }
    pub fn time(self) -> bool {
        self.0 & Self::TIME.0 != 0
    }
    pub fn sample_time(self) -> bool {
        self.0 & Self::SAMPLE_TIME.0 != 0
    }
    pub fn state(self) -> bool {
        self.0 & Self::STATE.0 != 0
    }
    pub fn viewport(self) -> bool {
        self.0 & Self::VIEWPORT.0 != 0
    }
    pub fn library(self) -> bool {
        self.0 & Self::LIBRARY.0 != 0
    }
    pub fn pure(self) -> bool {
        self.0 & (Self::LOCAL | Self::WRITE | Self::ALL_EFFECTS).0 == 0
    }
    fn inputs(self) -> Self {
        Self(self.0 & (Self::OBSERVATION | Self::PARAMS.0))
    }
}

impl BitOr for Deps {
    type Output = Self;
    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}
impl BitOrAssign for Deps {
    fn bitor_assign(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

pub(crate) type Locations = HashMap<(usize, usize), Deps>;

#[derive(Default)]
pub(crate) struct Analysis {
    pub(crate) externs: Vec<super::externs::Declaration>,
    pub(super) module_names: Vec<String>,
    pub metered_loop: Option<Error>,
    pub inspection: bool,
    pub inputs: Deps,
    pub(super) random: bool,
    pub audio_time: bool,
    pub motion_shadow: Option<(usize, usize)>,
    pub locations: Locations,
    // Imported ordinary functions used as child constructors are valid tag
    // calls, unlike an interface change from element to a scalar helper.
    pub(super) child_calls: BTreeSet<(usize, usize)>,
    pub keys: Option<BTreeSet<String>>,
}

pub(crate) fn analyze(graph: &crate::modules::Graph, globals: &Env) -> Result<Analysis> {
    let modules = &graph.units;
    let order = &graph.order;
    let mut result = Analysis::default();
    // Most documents do not use observations. Avoid allocating flow data for
    // them. Local library calls do not read the observation namespace.
    let mut interesting = false;
    let mut host_reads = Vec::new();
    for (file, module) in modules.iter().enumerate() {
        // Closed IR pages contain no references, effects or declarations.
        if module.program.pages().is_some() {
            continue;
        }
        result.inspection |= module.builtins.iter().any(|(_, name)| *name == "inspect");
        // A fully static template may still bind tagged library signatures.
        // Check them before emission, including on independently linked units.
        interesting |= module
            .builtins
            .iter()
            .any(|(_, name)| vela_stdlib::binding::tag(name, true).is_some());
        let mut stack = Vec::new();
        walk::block(&mut stack, &module.program.block);

        walk::walk(stack, |item| {
            match item {
                walk::Item::S(s) => match &s.kind {
                    S::Function {
                        external: true,
                        name,
                        params,
                        ..
                    } => {
                        interesting = true;
                        result.externs.push(super::externs::Declaration {
                            file,
                            at: s.at,
                            name: name.clone(),
                            names: params
                                .iter()
                                .flat_map(Expr::binding_names)
                                .map(str::to_owned)
                                .collect(),
                        });
                    }
                    S::Setting(Directive::Duration, _, None) => interesting = true,
                    _ => (),
                },
                // Random stream assignment must survive separate compilation.
                // Inspect decoded property keys, never the diagnostic text.
                walk::Item::E(Expr {
                    kind: E::Str(key), ..
                }) if key.as_ref() == "random" => {
                    result.random = true;
                }
                walk::Item::E(Expr {
                    kind: E::Id(k), at, ..
                }) => match k.as_str() {
                    "time" | "keyframes" => interesting = true,
                    "state" => host_reads.push(((file, *at), Deps::STATE)),
                    "viewport" => host_reads.push(((file, *at), Deps::VIEWPORT)),
                    vela_stdlib::binding::INPUT => host_reads.push(((file, *at), Deps::LIBRARY)),
                    _ => (),
                },
                walk::Item::E(Expr {
                    kind: E::Fragment(_) | E::Named(..),
                    ..
                }) => interesting = true,
                _ => (),
            }
            true
        });
    }
    if modules
        .iter()
        .any(|m| !m.program.contracts.params.is_empty())
    {
        result.inputs |= Deps::PARAMS;
    }
    if !interesting && host_reads.is_empty() {
        return Ok(result);
    }
    result.keys = Some(BTreeSet::new());
    let mut pass = Pass {
        globals,
        result,
        scopes: Vec::new(),
        objects: Vec::new(),
        fragment_boundary: None,
        test_reads: None,
        callbacks: Vec::new(),
        active: Vec::new(),
        collecting: None,
        branch: None,
        optional: 0,
        returns: None,
        guard: Deps::default(),
        exits: Deps::default(),
        file: 0,
        scope: 0,
        work: 0,
        function: 0,
        audio: None,
        bounds: HashMap::new(),
    };
    let mut roots = vec![0; modules.len()];
    for &file in order {
        let m = &modules[file];
        pass.file = file;
        pass.scope = pass.new_scope(None);
        roots[file] = pass.scope;
        for p in &m.program.contracts.params {
            pass.define(&p.name, Fact::from(Deps::PARAMS));
        }
        let mut namespaces = m.namespaces::<Object>();
        for (alias, native) in &m.builtins {
            let fact = match native.as_str() {
                name if vela_stdlib::binding::external(name) => Fact::kind(Kind::External),
                name if vela_stdlib::binding::tag(name, true).is_some() => {
                    Fact::kind(Kind::Library(name))
                }
                name if vela_stdlib::binding::samples_callbacks(name) => Fact::kind(Kind::Sampled),
                _ => Fact::default(),
            };
            pass.import(&mut namespaces, alias, fact)?;
        }
        for (alias, target, name) in &m.imports {
            let binding = pass.scopes[roots[*target]]
                .vars
                .get(name.as_str())
                .copied()
                .ok_or_else(|| {
                    pass.error(0, "E_EXPORT", format!("Unknown exported binding {name}"))
                })?;
            pass.import(&mut namespaces, alias, binding)?;
        }
        for (name, members) in namespaces {
            let fact = pass.allocate(Fact::kind(Kind::Namespace), members);
            pass.define(name, fact);
        }
        pass.statements(&m.program.block)?;
    }
    // A callback chosen through a computed property may not resolve to one
    // specific body. Projection is an optimization, so retain whole inputs
    // for unvisited host reads instead of silently omitting their fields.
    for (site, input) in host_reads {
        if !pass.result.locations.contains_key(&site) {
            pass.result.inputs |= input;
            if input.state() {
                pass.result.keys = None;
            }
        }
    }
    Ok(pass.result)
}

fn id(e: &Expr) -> Option<&str> {
    if let E::Id(s) = &e.kind {
        Some(s)
    } else {
        None
    }
}
fn string(e: &Expr) -> Option<&str> {
    if let E::Str(s) = &e.kind {
        Some(s)
    } else {
        None
    }
}

#[derive(Clone, Copy)]
struct Function<'a> {
    is_macro: bool,
    name: &'a str,
    file: usize,
    at: usize,
    scope: usize,
    params: &'a [Expr],
    body: FunctionBody<'a>,
}
#[derive(Clone, Copy)]
enum FunctionBody<'a> {
    External,
    Expr(&'a Expr),
    Block(&'a Block),
    Fragment(&'a Block),
}
#[derive(Clone, Copy, Default)]
enum Kind<'a> {
    #[default]
    Value,
    /// A literal cannot be a recipe, unlike an unresolved call result.
    Scalar,
    Function(Function<'a>),
    Callbacks(usize),
    External,
    Library(&'a str),
    Sampled,
    Timeline {
        fixed_duration: bool,
    },
    Array,
    Collection,
    Namespace,
    Method {
        receiver: usize,
        array: bool,
    },
}

/// A bound need not have a compile-time numeric value. A parameter, captured
/// constant or fixed allocation has a finite extent in any given instance.
#[derive(Clone, Copy)]
struct Bound {
    lo: bool,
    hi: bool,
}
impl Bound {
    const FIXED: Self = Self { lo: true, hi: true };
    const OPEN: Self = Self {
        lo: false,
        hi: false,
    };
    fn finite(self) -> bool {
        self.lo && self.hi
    }
    fn either(self, b: Self) -> Self {
        Self {
            lo: self.lo && b.lo,
            hi: self.hi && b.hi,
        }
    }
    fn neg(self) -> Self {
        Self {
            lo: self.hi,
            hi: self.lo,
        }
    }
}

#[derive(Clone, Copy)]
struct Fact<'a> {
    deps: Deps,
    bound: Bound,
    kind: Kind<'a>,
    fields: Option<usize>,
}
impl Default for Fact<'_> {
    fn default() -> Self {
        Self::from(Deps::default())
    }
}
impl<'a> From<Deps> for Fact<'a> {
    fn from(deps: Deps) -> Self {
        Self {
            deps,
            kind: Kind::Value,
            fields: None,
            bound: if deps.dynamic() {
                Bound::OPEN
            } else {
                Bound::FIXED
            },
        }
    }
}
impl<'a> Fact<'a> {
    fn kind(k: Kind<'a>) -> Self {
        Self {
            kind: k,
            ..Self::default()
        }
    }
    fn with(mut self, d: Deps) -> Self {
        self.deps |= d;
        self
    }
    fn bounded(mut self, b: Bound) -> Self {
        self.bound = b;
        self
    }
    fn either(self, b: Self) -> Self {
        let mut x = Self::from(self.deps | b.deps).bounded(self.bound.either(b.bound));
        if self.fields == b.fields {
            x.fields = self.fields;
        }
        x.kind = match (self.kind, b.kind) {
            (Kind::Array, Kind::Array) => Kind::Array,
            (Kind::Collection, Kind::Collection) => Kind::Collection,
            (Kind::External, _) | (_, Kind::External) => Kind::External,
            (Kind::Sampled, _) | (_, Kind::Sampled) => Kind::Sampled,
            _ => Kind::Value,
        };
        x
    }
}

struct Scope<'a> {
    parent: Option<usize>,
    function: usize,
    vars: HashMap<&'a str, Fact<'a>>,
}
// Mirror the execution stack's caller coordinates, without allocating
// display strings on the successful analysis path.
struct CallSite<'a> {
    objects: usize,
    dynamic: bool,
    target: (usize, usize),
    name: &'a str,
    caller: usize,
    at: usize,
    write: Option<usize>,
}

// A loop condition can hide reads behind a helper call. Associate each
// allocation with its outer expression so an independent clamp still counts.
#[derive(Default)]
struct TestReads {
    depth: usize,
    objects: Vec<(usize, usize)>,
}

// A waveform runs against the bindings and objects at its declaration.
// Save only captures it touches and discard event-local allocations.
#[derive(Default)]
struct Event<'a> {
    scopes: usize,
    objects: usize,
    callbacks: usize,
    cells: HashMap<(usize, &'a str), Fact<'a>>,
    saved: HashMap<usize, Object<'a>>,
}

#[derive(Default)]
struct Branch<'a> {
    scopes: usize,
    cells: BTreeMap<(usize, &'a str), Fact<'a>>,
}

struct Pass<'a> {
    collecting: Option<Vec<Fact<'a>>>,
    branch: Option<Branch<'a>>,
    optional: usize,
    globals: &'a Env,
    scopes: Vec<Scope<'a>>,
    objects: Vec<Object<'a>>,
    fragment_boundary: Option<usize>,
    test_reads: Option<TestReads>,
    callbacks: Vec<Vec<Function<'a>>>,
    active: Vec<CallSite<'a>>,
    guard: Deps,
    exits: Deps,
    returns: Option<Fact<'a>>,
    result: Analysis,
    scope: usize,
    file: usize,
    function: usize,
    audio: Option<Event<'a>>,
    work: usize,
    bounds: HashMap<(usize, usize), Bound>,
}

impl<'a> Pass<'a> {
    fn new_scope(&mut self, parent: Option<usize>) -> usize {
        let i = self.scopes.len();
        self.scopes.push(Scope {
            parent,
            function: self.function,
            vars: HashMap::new(),
        });
        i
    }
    fn define(&mut self, key: &'a str, value: Fact<'a>) {
        self.scopes[self.scope].vars.insert(key, value);
    }
    fn import(
        &mut self,
        namespaces: &mut BTreeMap<&str, Object<'a>>,
        alias: &'a str,
        value: Fact<'a>,
    ) -> Result<()> {
        if let Some((ns, name)) = alias.split_once('.') {
            let members = namespaces
                .get_mut(ns)
                .ok_or_else(|| self.error(0, "E_PROGRAM", "Invalid module namespace"))?;
            members.members.insert(Cow::Borrowed(name), value);
        } else {
            self.define(alias, value);
        }
        Ok(())
    }
    fn assign_cell(&mut self, owner: usize, key: &'a str, next: Fact<'a>) {
        let old = self.scopes[owner].vars[key];
        if let Some(event) = self.audio.as_mut().filter(|e| owner < e.scopes) {
            event.cells.entry((owner, key)).or_insert(old);
        }
        if let Some(branch) = self.branch.as_mut().filter(|b| owner < b.scopes) {
            branch.cells.entry((owner, key)).or_insert(old);
        }
        self.scopes[owner].vars.insert(key, next);
    }

    // Evaluate each arm against the same incoming lexical cells. Only log
    // existing cells actually written; allocations and closures retain IDs.
    fn alternatives<T>(
        &mut self,
        at: usize,
        mut arm: impl FnMut(&mut Self, bool) -> Result<T>,
    ) -> Result<(T, T)> {
        let outer = self.branch.replace(Branch {
            scopes: self.scopes.len(),
            ..Branch::default()
        });
        let yes = arm(self, true)?;
        let mut left = std::mem::take(&mut self.branch.as_mut().unwrap().cells);
        for (&(owner, key), value) in &mut left {
            std::mem::swap(self.scopes[owner].vars.get_mut(key).unwrap(), value);
        }
        let no = arm(self, false)?;
        let right = std::mem::replace(&mut self.branch, outer).unwrap();
        for ((owner, key), old) in right.cells {
            let value = self.scopes[owner].vars.insert(key, old).unwrap();
            let other = left.remove(&(owner, key)).unwrap_or(old);
            let next = self.merge(&[other, value], at)?;
            self.assign_cell(owner, key, next);
        }
        for ((owner, key), value) in left {
            let next = self.merge(&[value, self.scopes[owner].vars[key]], at)?;
            self.assign_cell(owner, key, next);
        }
        Ok((yes, no))
    }
    fn resolve(&self, key: &str) -> Option<usize> {
        let mut s = self.scope;
        loop {
            if self.scopes[s].vars.contains_key(key) {
                return Some(s);
            }
            s = self.scopes[s].parent?;
        }
    }
    fn lookup(&self, key: &str) -> Option<Fact<'a>> {
        self.resolve(key)
            .map(|scope| self.current(self.scopes[scope].vars[key]))
    }
    fn remember(&mut self, at: usize, d: Deps) {
        *self.result.locations.entry((self.file, at)).or_default() |= d;
        self.result.audio_time |= d.sample_time();
        self.result.inputs |= Deps(d.inputs().0 & !Deps::SAMPLE_TIME.0);
    }
    fn check_wave_capture(&self, d: Deps, at: usize) -> Result<()> {
        if d.time() {
            return Err(self.invalid(
                d,
                at,
                "E_STAGE",
                "Waveforms cannot capture frame time. Read time inside the waveform or a function it calls",
            ));
        }
        Ok(())
    }
    fn error(&self, at: usize, code: &str, why: impl Into<String>) -> Error {
        self.invalid(Deps::default(), at, code, why)
    }
    fn invalid(&self, deps: Deps, at: usize, code: &str, why: impl Into<String>) -> Error {
        let mut e = Error::new(at, code, why);
        e.file = Some(self.file);
        for call in &self.active {
            let name = if call.name.is_empty() {
                "<lambda>"
            } else {
                call.name
            };
            e.stack.push((name.into(), call.at));
            e.call_files.push(call.caller);
        }
        let d = deps | self.guard;
        if d.dynamic() {
            let names = [
                (d.time() || d.sample_time(), "time"),
                (d.state(), "state"),
                (d.viewport(), "viewport"),
                (d.library(), vela_stdlib::binding::INPUT),
            ]
            .into_iter()
            .filter_map(|(read, name)| read.then_some(name))
            .collect::<Vec<_>>();
            e.message
                .push_str(&format!(" (depends on {})", names.join(", ")));
            e.details
                .insert("observation_inputs".into(), serde_json::json!(names));
        }
        e
    }
    fn visit(&mut self, at: usize) -> Result<()> {
        self.work += 1;
        if self.work > 1_000_000 {
            return Err(self.error(
                at,
                "E_STAGE",
                "Observation analysis exceeded one million operations. Simplify the call graph",
            ));
        }
        Ok(())
    }
}
