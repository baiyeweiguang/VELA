//! Incremental queries across compiler runs. Only detached data and SVG
//! nodes are replayed. Mutable references stay in their own build.
use crate::{
    ir::{ExprKind, Stmt, StmtKind},
    Closure, Env, Execution, Flow, Node, Result, Value,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as Json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

mod inputs;
mod meter;
mod nodes;
mod observer;
mod store;
use inputs::{Code, Detached, Snapshot};
pub(crate) use meter::{Cost, Meter};
pub(crate) use observer::observe;
pub(crate) use store::Fragments;
pub use store::{enabled, index_valid, object_names, product_get, product_put};

#[derive(Default)]
pub struct Cache {
    store: Option<store::Store>,
    pub(crate) fragments: Option<Fragments>,
    pub(crate) replayed: usize,
    active: bool,
    sampling: bool,
    calls: HashMap<(usize, usize), usize>,
}

fn key(vm: &Execution, kind: &str, code: &str, extra: &str, stream: u64) -> String {
    let opts = &vm.options;
    let config = (
        &vm.budget.limits,
        &opts.inputs,
        stream,
        opts.optimization,
        opts.strict_svg,
        opts.optimize_2d,
        opts.rendering_key(),
        &opts.svg_target,
        opts.sample_rate,
        opts.numeric,
    );
    let parents: Vec<_> = vm
        .document
        .parents
        .iter()
        .map(|n| (&n.name, &n.attrs, &n.namespace))
        .collect();
    let calls: Vec<_> = vm.stack.iter().map(|(n, _)| n).collect();
    let context = (
        &vm.call_files,
        vm.file,
        vm.initializing_module,
        parents,
        calls,
        vm.trace.scope_ids.len(),
        vm.document.canvas_active,
        &vm.document.canvas,
        &vm.document.namespaces,
        &vm.document.actual_ns,
    );
    store::fingerprint(&(kind, code, extra, config, context))
}

struct Query {
    kind: &'static str,
    key: String,
    env: Env,
    code: Code,
    args: Vec<Value>,
    before: Snapshot,
    meter: Meter,
}
impl Query {
    fn start(
        vm: &Execution,
        kind: &'static str,
        env: &Env,
        code: Code,
        args: &[Value],
        extra: &str,
    ) -> Option<Self> {
        let before = Snapshot::capture(vm, kind, env, &code, args, None, None)?;
        // Equal-length sounds in a loop share the same context. Give each
        // waveform and its captures their own history, independent of timing.
        let key = if kind == "pcm" {
            key(
                vm,
                kind,
                &code.hash,
                &before.digest(),
                if code.independent_samples {
                    0
                } else {
                    vm.observation.stream
                },
            )
        } else {
            key(vm, kind, &code.hash, extra, vm.observation.stream)
        };
        Some(Self {
            kind,
            key,
            env: env.clone(),
            code,
            args: args.to_vec(),
            before,
            meter: Meter::start(vm),
        })
    }
    fn input_hash(&self, vm: &Execution, reads: &[String]) -> Option<String> {
        if self.kind != "function" {
            return Some(self.before.digest());
        }
        let inputs = Snapshot::capture(
            vm,
            self.kind,
            &self.env,
            &self.code,
            &self.args,
            Some(reads),
            None,
        )?;
        Some(inputs.digest())
    }
    fn get(&self, vm: &mut Execution) -> Option<(Arc<Product>, Cost)> {
        for row in store::candidates(vm, &self.key) {
            if row.kind != self.kind {
                continue;
            }
            let Some(cost) = Cost::decode(vm, &row.meta) else {
                continue;
            };
            if row.inputs != self.input_hash(vm, &row.reads)? {
                continue;
            }
            if let Some(data) = store::get(vm, &self.key, &row) {
                return Some((data, cost));
            }
        }
        None
    }
    fn run<T>(
        &self,
        vm: &mut Execution,
        f: impl FnOnce(&mut Execution) -> Result<T>,
    ) -> Result<(T, Vec<String>)> {
        vm.cache.active = true;
        let dynamic = self.kind == "function";
        if dynamic {
            observer::start();
        }
        let result = f(vm);
        let reads = if dynamic {
            observer::stop(&self.code.names)
        } else {
            vec![]
        };
        vm.cache.active = false;
        Ok((result?, reads))
    }
    fn put(self, vm: &mut Execution, data: Product, reads: Vec<String>) -> Option<()> {
        if vm.options.svg_only && vm.cache.fragments.is_none() {
            return None;
        }
        let meta = self.meter.finish(vm)?;
        self.put_measured(vm, data, reads, meta)
    }
    fn put_measured(
        self,
        vm: &mut Execution,
        data: Product,
        reads: Vec<String>,
        meta: Json,
    ) -> Option<()> {
        let after = Snapshot::capture(
            vm,
            self.kind,
            &self.env,
            &self.code,
            &self.args,
            None,
            Some(&self.before),
        )?;
        if !self.before.matches(&after) {
            return None;
        }
        let hash = self.input_hash(vm, &reads)?;
        store::put(vm, self.key, self.kind, hash, reads, data, meta);
        Some(())
    }
    fn save_fragment(self, vm: &mut Execution) -> Option<()> {
        if vm.document.parents.is_empty() && vm.document.nodes.len() != self.meter.first_node {
            return None;
        }
        // A changed capture still executes the whole query. Avoid copying its
        // tree and trace if the resident history cannot publish the result.
        let meta = self.meter.finish(vm)?;
        if let Some(history) = &vm.cache.fragments {
            if !history.admits_fragment(&self.key, &meta) {
                return None;
            }
        } else if vm.options.svg_only {
            return None;
        }
        let nodes = nodes::encode(
            vm,
            vm.document.nodes.get(self.meter.first_node..)?,
            &self.before.offsets,
            self.meter.first_id,
            false,
        )?;
        let writes = if self.kind == "loop" {
            self.before.writes(vm)?
        } else {
            vec![]
        };
        let frames = nodes::pack_frames(vm, self.meter.first_id, &self.before.offsets)?;
        let fragment = Fragment {
            nodes,
            writes,
            frames,
        };
        self.put_measured(vm, Product::Scene(fragment), vec![], meta)
    }
    fn replay_fragment(&self, vm: &mut Execution) -> Option<()> {
        let (data, cost) = self.get(vm)?;
        // Only mutable, source-relative fields belong to this execution.
        let Product::Scene(fragment) = &*data else {
            return None;
        };
        let mut nodes = fragment.nodes.clone();
        let mut frames = fragment.frames.clone();
        nodes::decode(vm, &mut nodes, &self.before.offsets, None)?;
        nodes::unpack_frames(vm, &mut frames, &self.before.offsets)?;
        self.before.replay(vm, &fragment.writes)?;
        vm.trace.frames.extend(frames);
        vm.document.nodes.extend(nodes);
        cost.apply(vm);
        Some(())
    }
    fn save_initializers(self, vm: &mut Execution, names: &[String]) -> Option<()> {
        let mut seen = self.before.seen();
        let values = names
            .iter()
            .map(|name| Detached::take(vm, &self.env.get(name, 0).ok()?, &mut seen))
            .collect::<Option<Vec<_>>>()?;
        self.put(vm, Product::Bindings(values), vec![])
    }
    fn replay_initializers(&self, vm: &mut Execution, names: &[String]) -> Option<()> {
        let (data, cost) = self.get(vm)?;
        let Product::Bindings(values) = &*data else {
            return None;
        };
        if values.len() != names.len()
            || !names
                .iter()
                .all(|name| matches!(self.env.lookup(name), Some((_, Value::Unset, false))))
        {
            return None;
        }
        for (name, v) in names.iter().zip(values) {
            self.env.set(name, v.value(vm), 0, true).ok()?;
        }
        cost.apply(vm);
        Some(())
    }
}

/// A resident entry pins an immutable value. Disk codecs are used only by
/// the persistent store, so hits do not reserialize a tree or sample block.
#[derive(Clone)]
enum Product {
    Scene(Fragment),
    Projection(usize, Vec<Node>),
    Bindings(Vec<Detached>),
    Value(Detached),
    Pcm(Vec<f32>),
    Bytes(Vec<u8>),
}

#[derive(Serialize, Deserialize, Clone)]
struct Fragment {
    frames: Vec<Json>,
    nodes: Vec<Node>,
    writes: Vec<(usize, Detached)>,
}

pub(crate) fn sampling(vm: &Execution) -> bool {
    vm.cache.sampling
}

fn queryable(vm: &Execution) -> bool {
    vm.binding.facts.externs.is_empty()
        && (enabled(vm) || vm.cache.fragments.is_some())
        && !vm.verification.guarded
        && !vm.cache.active
        && !vm.capturing()
        && !vm.options.observe
        && vm.trace.on_expansion.is_none()
}
fn macro_call(stmt: &Stmt, env: &Env) -> bool {
    let StmtKind::Expr(expr) = &stmt.kind else {
        return false;
    };
    let ExprKind::Call(target, ..) = &expr.kind else {
        return false;
    };
    let ExprKind::Id(name) = &target.kind else {
        return false;
    };
    matches!(env.lookup(name),Some((_,Value::Function(f),_)) if f.is_macro)
}

impl Execution {
    fn statement_query(&self, s: &Stmt, env: &Env, visual: bool) -> Option<Query> {
        // An outer dynamic group must not swallow the independent queries
        // for fixed loops, helpers and child groups within it.
        if !visual
            || self.logical.is_some()
            || !queryable(self)
            || self.cache.fragments.is_some() && self.binding.deps(self.file, s.at).dynamic()
        {
            return None;
        }
        let kind = match &s.kind {
            StmtKind::Declare {
                mutable: false,
                bindings,
            } if (self.initializing_module
                || self.cache.fragments.is_some() && self.binding.deps(self.file, s.at).pure())
                && bindings.iter().any(|(_, v)| {
                    v.as_ref().is_some_and(|e| {
                        !matches!(
                            e.kind,
                            ExprKind::Num(_)
                                | ExprKind::Str(_)
                                | ExprKind::Null
                                | ExprKind::Bool(_)
                                | ExprKind::Id(_)
                                | ExprKind::Lambda(..)
                        )
                    })
                }) =>
            {
                "module_const"
            }
            // Keep independent macro calls as separate queries, so editing
            // one loop argument does not invalidate the other instances.
            StmtKind::Loop { body, .. } if !body.code.iter().any(|s| macro_call(s, env)) => "loop",
            // Only cache XML containers here. Calls can own nested queries
            // and must preserve their own trace and callback boundaries.
            StmtKind::Element(name, fields, Some(_))
                if !self.document.parents.is_empty()
                    && !env.has(name)
                    && (crate::svg::native_tag(name) || crate::svg::markup_tag(name, fields)) =>
            {
                "visual"
            }
            _ => return None,
        };
        let mut code = Code::instructions(s)?;
        if kind == "module_const" {
            for name in &s.names {
                code.names.shift_remove(name);
            }
        }
        Query::start(self, kind, env, code, &[], "")
    }
    pub(crate) fn statement(&mut self, s: &Stmt, env: &Env, visual: bool) -> Result<Flow> {
        let Some(query) = self.statement_query(s, env, visual) else {
            return self.statement_uncached(s, env, visual);
        };
        if query.kind == "module_const" {
            if query.replay_initializers(self, &s.names).is_some() {
                return Ok(Flow::Next);
            }
            let (flow, _) = query.run(self, |vm| vm.statement_uncached(s, env, visual))?;
            if matches!(flow, Flow::Next) {
                query.save_initializers(self, &s.names);
            }
            return Ok(flow);
        }
        if query.replay_fragment(self).is_some() {
            return Ok(Flow::Next);
        }
        let (flow, _) = query.run(self, |vm| vm.statement_uncached(s, env, visual))?;
        if matches!(flow, Flow::Next) {
            query.save_fragment(self);
        }
        Ok(flow)
    }

    pub(crate) fn expand(&mut self, f: &Closure, env: &Env, at: usize) -> Result<()> {
        let query = if queryable(self) && !self.document.parents.is_empty() {
            let extra = store::fingerprint(&(
                self.document.macro_ns.get(&(f.file, f.at)),
                env.bindings(false),
            ));
            Code::instructions(&f.body)
                .and_then(|code| Query::start(self, "macro", env, code, &[], &extra))
        } else {
            None
        };
        let Some(query) = query else {
            if self.extension_active() {
                return (self.provider(at)?.expand)(self, f, env, at);
            }
            return self.expand_uncached(f, env, at);
        };
        if query.replay_fragment(self).is_some() {
            return Ok(());
        }
        query.run(self, |vm| vm.expand_uncached(f, env, at))?;
        query.save_fragment(self);
        Ok(())
    }

    pub(crate) fn invoke_closure(
        &mut self,
        f: &Closure,
        args: Vec<Value>,
        at: usize,
        visual: bool,
    ) -> Result<Value> {
        if f.is_macro || self.stack.len() != 1 || !queryable(self) {
            return self.invoke_closure_uncached(f, args, at, visual);
        }
        let count = self.cache.calls.entry((f.file, f.at)).or_default();
        *count += 1;
        if *count > 64 {
            return self.invoke_closure_uncached(f, args, at, visual);
        }
        let query = Code::instructions(&(&f.params, &f.body))
            .and_then(|code| Query::start(self, "function", &f.env, code, &args, ""));
        let Some(query) = query else {
            return self.invoke_closure_uncached(f, args, at, visual);
        };
        if let Some((data, cost)) = query.get(self) {
            if let Product::Value(value) = &*data {
                // Detached values contain no allocation paths. Replaying an object
                // as a fresh call-site allocation would change its identity.
                if self.logical.is_some()
                    && matches!(value, Detached::Object(..) | Detached::Array(..))
                {
                    return self.invoke_closure_uncached(f, args, at, visual);
                }
                cost.apply(self);
                return Ok(value.value(self));
            }
        }
        let (value, reads) =
            query.run(self, |vm| vm.invoke_closure_uncached(f, args, at, visual))?;
        if let Some(out) = Detached::take(self, &value, &mut query.before.seen()) {
            query.put(self, Product::Value(out), reads);
        }
        Ok(value)
    }
}

/// Fingerprint the recipe and captured values once per event. Independent
/// blocks share the same proven read-only inputs. A stateful event is a
/// single query, subject to the usual post-execution mutation checks.
#[cfg(feature = "media")]
pub struct PcmPlan {
    query: Option<Query>,
    identity: String,
    independent: bool,
}

#[cfg(feature = "media")]
impl vela_stdlib::audio::schedule::Blocks<Execution> for PcmPlan {
    fn new(vm: &Execution, wave: &Value, epoch: Option<usize>, independent: bool) -> Self {
        let query = if queryable(vm) {
            let seeds = (!independent).then_some((vm.random.seed, vm.random.active_seed));
            let code = Code {
                hash: format!("sample-plan-2:{epoch:?}:{seeds:?}"),
                independent_samples: independent,
                ..Code::default()
            };
            Query::start(vm, "pcm", &vm.globals, code, std::slice::from_ref(wave), "")
        } else {
            None
        };
        let identity = query.as_ref().map_or_else(String::new, |q| q.key.clone());
        Self {
            query,
            identity,
            independent,
        }
    }

    fn can_split(&self) -> bool {
        self.independent && self.query.is_some()
    }

    fn block(
        &mut self,
        vm: &mut Execution,
        range: std::ops::Range<usize>,
        render: impl FnOnce(&mut Execution) -> Result<(usize, Vec<f32>)>,
    ) -> Result<(usize, Vec<f32>)> {
        let Some(query) = self.query.as_mut() else {
            if !queryable(vm) {
                return render(vm);
            }
            vm.cache.active = true;
            vm.cache.sampling = true;
            let result = render(vm);
            vm.cache.sampling = false;
            vm.cache.active = false;
            return result;
        };
        let frames = range.len();
        query.key = store::fingerprint(&(&self.identity, range.start, range.end));
        query.meter = Meter::start(vm);
        if let Some((data, cost)) = query.get(vm) {
            if let Product::Pcm(samples) = &*data {
                if let Some(block) = vm.audio.restore(samples, frames) {
                    cost.apply(vm);
                    return Ok(block);
                }
            }
        }
        vm.cache.sampling = true;
        let result = query.run(vm, render);
        vm.cache.sampling = false;
        let (out, _) = result?;
        if out.1.len() <= store::MAX_OBJECT / size_of::<f32>() {
            let data = Product::Pcm(out.1.clone());
            if self.independent {
                if let Some(meta) = query.meter.finish(vm) {
                    store::put(
                        vm,
                        query.key.clone(),
                        "pcm",
                        query.before.digest(),
                        vec![],
                        data,
                        meta,
                    );
                }
            } else if let Some(query) = self.query.take() {
                query.put(vm, data, vec![]);
            }
        }
        Ok(out)
    }
}

/// Pure modeling calls return ordinary mutable arrays. Only the detached
/// numeric data is shared, and every read creates a fresh VM object graph.
pub(crate) fn value(
    vm: &mut Execution,
    domain: (&[u8], &str, &str),
    name: &str,
    args: &[Value],
    at: usize,
    build: impl FnOnce(&mut Execution) -> Result<Value>,
) -> Result<Value> {
    struct Model {
        data: Detached,
        steps: usize,
        bytes: usize,
    }
    let Some(ports) = vm.binding.ports.clone().filter(|_| !sampling(vm)) else {
        return build(vm);
    };
    let Some(inputs) =
        Snapshot::capture(vm, "model", &vm.globals, &Code::default(), args, None, None)
    else {
        return build(vm);
    };
    let mut h = Sha256::new();
    h.update(domain.0);
    h.update(vm.budget.limits.array.to_le_bytes());
    h.update(name.as_bytes());
    h.update(inputs.digest());
    let key = h.finalize().into();
    if let Some(hit) = ports.spatial::<Model>(key) {
        if hit.steps <= vm.budget.limits.steps.saturating_sub(vm.budget.steps)
            && hit.bytes
                <= vm
                    .budget
                    .limits
                    .allocation
                    .saturating_sub(vm.budget.allocated)
        {
            vm.budget.charge(at, hit.steps, hit.bytes)?;
            vm.binding.stats.add(domain.1, 1);
            return Ok(hit.data.value(vm));
        }
    }
    let (steps, allocated) = (vm.budget.steps, vm.budget.allocated);
    let result = build(vm)?;
    vm.binding.stats.add(domain.2, 1);
    let bytes = vm.budget.allocated - allocated;
    if let Some(data) = Detached::take(vm, &result, &mut inputs.seen()) {
        ports.put_spatial(
            key,
            std::sync::Arc::new(Model {
                data,
                steps: vm.budget.steps - steps,
                bytes,
            }),
            bytes,
        );
    }
    Ok(result)
}

pub(crate) fn nodes(
    vm: &mut Execution,
    hash: String,
    positions: Vec<usize>,
    draw: impl FnOnce(&mut Execution) -> Result<Vec<Node>>,
) -> Result<Vec<Node>> {
    let positions = positions
        .into_iter()
        .map(|at| (usize::MAX, at))
        .collect::<Vec<_>>();
    let lookup = key(
        vm,
        "projection",
        &hash,
        &vm.extension.serial.to_string(),
        vm.observation.stream,
    );
    for row in store::candidates(vm, &lookup) {
        let Some(cost) = Cost::decode(vm, &row.meta) else {
            continue;
        };
        let Some(data) = store::get(vm, &lookup, &row) else {
            continue;
        };
        let Product::Projection(count, mut nodes) = Arc::unwrap_or_clone(data) else {
            continue;
        };
        if nodes::decode(vm, &mut nodes, &positions, Some(count)).is_some() {
            cost.apply(vm);
            return Ok(nodes);
        }
    }
    let meter = Meter::start(vm);
    let count = vm.budget.node_count;
    let result = draw(vm)?;
    if vm.options.svg_only {
        return Ok(result);
    }
    if let Some(meta) = meter.finish(vm) {
        if let Some(nodes) = nodes::encode(vm, &result, &positions, meter.first_id, true) {
            store::put(
                vm,
                lookup,
                "projection",
                hash,
                vec![],
                Product::Projection(count, nodes),
                meta,
            );
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
