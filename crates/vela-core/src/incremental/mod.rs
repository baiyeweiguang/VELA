//! Incremental queries across compiler runs. Only detached data and SVG
//! nodes are replayed. Mutable references stay in their own build.
use crate::{
    syntax::{ExprKind, Stmt, StmtKind},
    Closure, Env, Flow, Node, Result, Value, Vm,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as Json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

mod inputs;
mod meter;
mod nodes;
mod observer;
mod store;
use inputs::{Code, Detached, Snapshot};
use meter::{Cost, Meter};
pub(crate) use observer::observe;
pub use store::{enabled, index_valid, object_names, product_get, product_put};

#[derive(Default)]
pub struct Cache {
    store: Option<store::Store>,
    active: bool,
    sampling: bool,
    calls: HashMap<(usize, usize), usize>,
}

fn key(vm: &Vm, kind: &str, code: &str, extra: &str) -> String {
    let opts = &vm.options;
    let config = (
        &vm.limits,
        opts.optimization,
        opts.strict_svg,
        opts.optimize_2d,
        opts.projection_digits,
        opts.visual_error,
        &opts.svg_target,
        opts.sample_rate,
        opts.numeric,
        opts.jobs,
    );
    let parents: Vec<_> = vm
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
        vm.scope_ids.len(),
        vm.canvas_active,
        &vm.canvas,
        &vm.namespaces,
        &vm.actual_ns,
    );
    let clock = if kind == "pcm" {
        None
    } else {
        vm.clock.as_ref()
    };
    store::fingerprint(&(kind, code, extra, config, context, clock))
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
        vm: &Vm,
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
            key(vm, kind, &code.hash, &before.digest())
        } else {
            key(vm, kind, &code.hash, extra)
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
    fn get(&self, vm: &mut Vm) -> Option<(Vec<u8>, Cost)> {
        for row in store::candidates(vm, &self.key) {
            if row.kind != self.kind {
                continue;
            }
            let Some(cost) = Cost::decode(vm, &row.meta) else {
                continue;
            };
            let hash = if self.kind == "function" {
                Snapshot::capture(
                    vm,
                    self.kind,
                    &self.env,
                    &self.code,
                    &self.args,
                    Some(&row.reads),
                    None,
                )?
                .digest()
            } else {
                self.before.digest()
            };
            if row.inputs != hash {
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
        vm: &mut Vm,
        f: impl FnOnce(&mut Vm) -> Result<T>,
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
    fn put(self, vm: &mut Vm, data: Vec<u8>, reads: Vec<String>) -> Option<()> {
        if vm.options.svg_only {
            return None;
        }
        let meta = self.meter.finish(vm)?;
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
        let hash = if self.kind == "function" {
            Snapshot::capture(
                vm,
                self.kind,
                &self.env,
                &self.code,
                &self.args,
                Some(&reads),
                None,
            )?
            .digest()
        } else {
            self.before.digest()
        };
        store::put(vm, self.key, self.kind, hash, reads, data, meta);
        Some(())
    }
    fn save_fragment(self, vm: &mut Vm) -> Option<()> {
        if vm.parents.is_empty() && vm.nodes.len() != self.meter.first_node {
            return None;
        }
        let nodes = nodes::encode(
            vm,
            vm.nodes.get(self.meter.first_node..)?,
            &self.before.offsets,
            self.meter.first_id,
            false,
        )?;
        let writes = if self.kind == "loop" {
            self.before.writes()?
        } else {
            vec![]
        };
        let frames = nodes::pack_frames(vm, self.meter.first_id, &self.before.offsets)?;
        let fragment = Fragment {
            nodes,
            writes,
            frames,
        };
        let data = serde_json::to_vec(&fragment).ok()?;
        self.put(vm, data, vec![])
    }
    fn replay_fragment(&self, vm: &mut Vm) -> Option<()> {
        let (data, cost) = self.get(vm)?;
        let mut fragment: Fragment = serde_json::from_slice(&data).ok()?;
        nodes::decode(vm, &mut fragment.nodes, &self.before.offsets, false)?;
        nodes::unpack_frames(vm, &mut fragment.frames, &self.before.offsets)?;
        self.before.replay(fragment.writes)?;
        vm.frames.extend(fragment.frames);
        vm.nodes.extend(fragment.nodes);
        cost.apply(vm);
        Some(())
    }
    fn save_initializers(self, vm: &mut Vm, names: &[&str]) -> Option<()> {
        let mut seen = self.before.seen();
        let values = names
            .iter()
            .map(|name| Detached::take(&self.env.get(name, 0).ok()?, &mut seen))
            .collect::<Option<Vec<_>>>()?;
        self.put(vm, serde_json::to_vec(&values).ok()?, vec![])
    }
    fn replay_initializers(&self, vm: &mut Vm, names: &[&str]) -> Option<()> {
        let (data, cost) = self.get(vm)?;
        let values: Vec<Detached> = serde_json::from_slice(&data).ok()?;
        if values.len() != names.len()
            || !names
                .iter()
                .all(|name| matches!(self.env.lookup(name), Some((_, Value::Unset, false))))
        {
            return None;
        }
        for (name, v) in names.iter().zip(values) {
            self.env.set(name, v.value(), 0, true).ok()?;
        }
        cost.apply(vm);
        Some(())
    }
}

#[derive(Serialize, Deserialize)]
struct Fragment {
    frames: Vec<Json>,
    nodes: Vec<Node>,
    writes: Vec<(usize, Detached)>,
}

pub(crate) fn sampling(vm: &Vm) -> bool {
    vm.cache.sampling
}

fn queryable(vm: &Vm) -> bool {
    enabled(vm)
        && !vm.verification.guarded
        && !vm.cache.active
        && !vm.in_scene()
        && vm.sample.is_none()
        && !vm.options.observe
        && vm.on_expansion.is_none()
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

impl Vm {
    fn statement_query(&self, s: &Stmt, env: &Env, visual: bool) -> Option<Query> {
        if !visual || !queryable(self) {
            return None;
        }
        let kind = match &s.kind {
            StmtKind::Declare {
                mutable: false,
                bindings,
            } if self.initializing_module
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
            StmtKind::Element(_, _, body)
                if !self.parents.is_empty() && (body.is_some() || self.clock.is_some()) =>
            {
                "visual"
            }
            _ => return None,
        };
        let mut code = Code::syntax(s)?;
        if kind == "module_const" {
            for name in s.binding_names() {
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
            let names = s.binding_names();
            if query.replay_initializers(self, &names).is_some() {
                return Ok(Flow::Next);
            }
            let (flow, _) = query.run(self, |vm| vm.statement_uncached(s, env, visual))?;
            if matches!(flow, Flow::Next) {
                query.save_initializers(self, &names);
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
        let query = if queryable(self) && !self.parents.is_empty() {
            let extra =
                store::fingerprint(&(self.macro_ns.get(&(f.file, f.at)), env.bindings(false)));
            Code::syntax(&f.body)
                .and_then(|code| Query::start(self, "macro", env, code, &[], &extra))
        } else {
            None
        };
        let Some(query) = query else {
            return self.space_expansion(|vm| vm.expand_uncached(f, env, at));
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
        let query = Code::syntax(&(&f.params, &f.body))
            .and_then(|code| Query::start(self, "function", &f.env, code, &args, ""));
        let Some(query) = query else {
            return self.invoke_closure_uncached(f, args, at, visual);
        };
        if let Some((data, cost)) = query.get(self) {
            if let Ok(value) = serde_json::from_slice::<Detached>(&data) {
                cost.apply(self);
                return Ok(value.value());
            }
        }
        let (value, reads) =
            query.run(self, |vm| vm.invoke_closure_uncached(f, args, at, visual))?;
        if let Some(out) = Detached::take(&value, &mut query.before.seen()) {
            if let Ok(data) = serde_json::to_vec(&out) {
                query.put(self, data, reads);
            }
        }
        Ok(value)
    }
}

/// PCM is local to an event. Track selection, absolute start and mix
/// clipping only affect subsequent block mix queries.
pub(crate) fn pcm(
    vm: &mut Vm,
    wave: &Value,
    frames: usize,
    visual: bool,
    render: impl FnOnce(&mut Vm) -> Result<(usize, Vec<f32>)>,
) -> Result<(usize, Vec<f32>)> {
    if !queryable(vm) || visual {
        return render(vm);
    }
    let code = Code {
        hash: format!("sample-plan-1:{frames}"),
        ..Code::default()
    };
    let Some(query) = Query::start(vm, "pcm", &vm.globals, code, std::slice::from_ref(wave), "")
    else {
        vm.cache.active = true;
        vm.cache.sampling = true;
        let result = render(vm);
        vm.cache.sampling = false;
        vm.cache.active = false;
        return result;
    };
    if let Some((data, cost)) = query.get(vm) {
        let channels = data.len().checked_div(4 * frames).unwrap_or(0);
        if (1..=2).contains(&channels) && data.len() == frames * channels * 4 {
            let samples: Vec<_> = data
                .chunks_exact(4)
                .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
                .collect();
            if samples.iter().all(|s| s.is_finite()) {
                cost.apply(vm);
                return Ok((channels, samples));
            }
        }
    }
    vm.cache.sampling = true;
    let result = query.run(vm, render);
    vm.cache.sampling = false;
    let (out, _) = result?;
    if out.1.len() <= 16 << 20 {
        query.put(
            vm,
            out.1.iter().flat_map(|v| v.to_le_bytes()).collect(),
            vec![],
        );
    }
    Ok(out)
}

pub(crate) fn projection(
    vm: &mut Vm,
    hash: String,
    positions: Vec<usize>,
    draw: impl FnOnce(&mut Vm) -> Result<Vec<Node>>,
) -> Result<Vec<Node>> {
    let positions = positions
        .into_iter()
        .map(|at| (usize::MAX, at))
        .collect::<Vec<_>>();
    let lookup = key(vm, "projection", &hash, &vm.space.panel_count.to_string());
    for row in store::candidates(vm, &lookup) {
        let Some(cost) = Cost::decode(vm, &row.meta) else {
            continue;
        };
        let Some(data) = store::get(vm, &lookup, &row) else {
            continue;
        };
        let Ok((count, mut nodes)) = serde_json::from_slice::<(usize, Vec<Node>)>(&data) else {
            continue;
        };
        if nodes::decode(vm, &mut nodes, &positions, true).is_some() {
            nodes::rebase_orders(&mut nodes, count, vm.node_count);
            cost.apply(vm);
            return Ok(nodes);
        }
    }
    let meter = Meter::start(vm);
    let count = vm.node_count;
    let result = draw(vm)?;
    if vm.options.svg_only {
        return Ok(result);
    }
    if let Some(meta) = meter.finish(vm) {
        if let Some(nodes) = nodes::encode(vm, &result, &positions, meter.first_id, true) {
            if let Ok(data) = serde_json::to_vec(&(count, nodes)) {
                store::put(vm, lookup, "projection", hash, vec![], data, meta);
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
