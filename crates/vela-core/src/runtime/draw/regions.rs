//! Partition the root block only at independent statement boundaries. Each
//! accepted range uses the same typed lowering as a wholly numeric document.
//! Declarations and effects always execute in their original lexical scope.
use super::*;
use crate::{runtime::binding_state::BindingState, Env, Execution, Flow};
use ir::walk::{walk, Item as Read};
use std::collections::BTreeSet;

pub(crate) struct Partition {
    body: ir::Statements,
    pub ranges: Vec<Region>,
    pub time: bool,
}
pub(crate) struct Region {
    code: Range<usize>,
    pub kernel: DrawKernel,
}

pub(crate) fn partition(
    unit: &ir::Program,
    graph: Option<&crate::modules::Graph>,
    binding: &BindingState,
    node_limit: usize,
) -> Option<Partition> {
    let (root, outer) = unit.block.code.split_last()?;
    let S::Element(tag, fields, Some(body)) = &root.kind else {
        return None;
    };
    if tag != "svg"
        || !binding.facts.inputs.time()
        || !unit.contracts.claims.is_empty()
        || !unit.contracts.annotations.is_empty()
        || !unit.exports.is_empty()
    {
        return None;
    }
    let view = dimensions(root, fields)?;
    let scope = ScopeIndex::new(unit, outer, body);
    let mut ranges = vec![];
    let mut captured = BTreeSet::new();
    let mut time = false;
    // Never group two independent loop nests into the same guard domain.
    // A declaration also ends the run: bindings must be evaluated by the VM.
    let mut start = 0;
    let mut stack = vec![];
    for (i, s) in body.code.iter().enumerate() {
        if matches!(
            s.kind,
            S::Declare { .. } | S::Function { .. } | S::Loop { .. }
        ) {
            if start < i {
                stack.push(start..i);
            }
            if matches!(s.kind, S::Loop { .. }) {
                stack.push(i..i + 1);
            }
            start = i + 1;
        }
    }
    if start < body.code.len() {
        stack.push(start..body.code.len());
    }
    stack.reverse();
    let mut fuel = MAX_WORK;
    while let Some(code) = stack.pop() {
        if !body.code[code.clone()]
            .iter()
            .any(|s| binding.deps(0, s.at).time())
        {
            continue;
        }
        let n = 1 + outer.len() + body.declarations.len() + code.len();
        let trial = if let Some(available) = fuel.checked_sub(n) {
            fuel = available;
            scope
                .project(outer, body, code.clone())
                .and_then(|(captures, selected, bindings)| {
                    let kernel = Source {
                        unit,
                        decls: &captures,
                        root,
                        body: &selected,
                        imports: bindings.contains(&Binding::Imports),
                        extent: view.size,
                        pages: None,
                    }
                    .lower(graph, None, &mut Stats::default())?;
                    // Fixed population lets the VM replay the same logical debit.
                    (!kernel.has_folds() && !variable_cost(&kernel.entry, &kernel.code))
                        .then_some((kernel, bindings))
                })
        } else {
            None
        };
        if let Some((mut kernel, bindings)) = trial {
            // The retained template or the VM fragment cache already owns
            // static output. It needs no per-observation guard or draw work.
            if !kernel.uses_time() {
                continue;
            }
            kernel.node_limit = node_limit;
            // Only the ROI proof needs this offset. Splice the untransformed
            // output under the retained root for rendering and inspection.
            kernel.region_offset = [view.transform[4], view.transform[5]];
            captured.extend(bindings);
            ranges.push(Region { code, kernel });
        } else if code.len() > 1 && fuel >= n {
            // Bisect rejected runs to isolate instructions with unknown effects.
            let mid = code.start + code.len() / 2;
            stack.push(mid..code.end);
            stack.push(code.start..mid);
        } else {
            time |= body.code[code].iter().any(|s| binding.deps(0, s.at).time());
        }
    }
    if ranges.is_empty() {
        return None;
    }
    time |= outer
        .iter()
        .enumerate()
        .any(|(i, s)| !captured.contains(&Binding::Outer(i)) && binding.deps(0, s.at).time());
    time |= body.declarations.iter().any(|&i| {
        !captured.contains(&Binding::Local(i)) && binding.deps(0, body.code[i].at).time()
    });
    Some(Partition {
        body: body.code.clone(),
        ranges,
        time,
    })
}

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
enum Binding {
    Outer(usize),
    Local(usize),
    Imports,
}

#[derive(Default)]
struct ScopeIndex<'a>(HashMap<&'a str, Vec<Binding>>);

impl<'a> ScopeIndex<'a> {
    fn new(unit: &'a ir::Program, outer: &'a [Stmt], body: &'a ir::Block) -> Self {
        let mut scope = ScopeIndex::default();
        for import in &unit.imports {
            for (_, local, _) in &import.names {
                scope.0.entry(local).or_default().push(Binding::Imports);
            }
        }
        for (binding, s) in outer
            .iter()
            .enumerate()
            .map(|(i, s)| (Binding::Outer(i), s))
            .chain(
                body.declarations
                    .iter()
                    .map(|&i| (Binding::Local(i), &body.code[i])),
            )
        {
            for name in &s.names {
                scope.0.entry(name).or_default().push(binding);
            }
        }
        scope
    }

    // A conservative transitive closure of reads. Keeping every shadowing
    // declaration lets ordinary lowering reject ambiguous or mutable captures.
    fn project(
        &self,
        outer: &[Stmt],
        body: &ir::Block,
        code: Range<usize>,
    ) -> Option<(Vec<Stmt>, Vec<Stmt>, BTreeSet<Binding>)> {
        let mut bindings = BTreeSet::new();
        let mut pending: Vec<_> = body.code[code.clone()].iter().collect();
        while let Some(stmt) = pending.pop() {
            if !walk(vec![Read::S(stmt)], |item| {
                let Read::E(e) = item else { return true };
                let E::Id(name) = &e.kind else { return true };
                let Some(found) = self.0.get(name.as_str()) else {
                    return true;
                };
                for &binding in found {
                    if !bindings.insert(binding) {
                        continue;
                    }
                    let s = match binding {
                        Binding::Outer(i) => &outer[i],
                        Binding::Local(i)
                            if i < code.start
                                || matches!(body.code[i].kind, S::Function { .. }) =>
                        {
                            &body.code[i]
                        }
                        Binding::Local(_) => return false,
                        Binding::Imports => continue,
                    };
                    if !matches!(
                        s.kind,
                        S::Declare { mutable: false, .. } | S::Function { .. }
                    ) {
                        return false;
                    }
                    pending.push(s);
                }
                true
            }) {
                return None;
            }
        }
        let mut captures = vec![];
        let mut selected = vec![];
        for &binding in &bindings {
            match binding {
                Binding::Outer(i) => captures.push(outer[i].clone()),
                Binding::Local(i) => selected.push(body.code[i].clone()),
                Binding::Imports => {}
            }
        }
        selected.extend_from_slice(&body.code[code]);
        Some((captures, selected, bindings))
    }
}

// The first ordinary execution measures the logical debit of each range.
// Replays skip only successful region guards, preserving the original order
// and scope of all residual instructions, including failing regions.
pub(crate) type Cost = Arc<crate::cache::Cost>;

#[derive(Clone)]
pub(crate) struct Slot {
    pub region: usize,
    pub emitted: Range<usize>,
    pub insert: usize,
    pub replace: usize,
    pub cost: Cost,
}

/// The population is fixed, but decimal widths change across poses.
/// A typed leaf has at most four scalar coordinates, width and opacity.
/// Reserve room for each JS binary64 spelling and SVG validation charge.
pub(crate) fn has_headroom(vm: &Execution, nodes: usize) -> bool {
    let text = nodes.saturating_mul(6 * 25);
    text <= vm
        .budget
        .limits
        .output
        .saturating_sub(vm.budget.output_bytes)
        && text.saturating_mul(4)
            <= vm
                .budget
                .limits
                .allocation
                .saturating_sub(vm.budget.allocated)
}

impl Slot {
    pub(crate) fn has_headroom(vm: &Execution) -> bool {
        has_headroom(vm, vm.region_slots.iter().map(|s| s.cost.nodes).sum())
    }
}

impl Partition {
    pub(crate) fn owns(&self, block: &ir::Block) -> bool {
        std::ptr::eq(self.body.as_slice(), block.code.as_slice())
    }

    pub(crate) fn execute(&self, vm: &mut Execution, env: &Env) -> crate::Result<Flow> {
        let mut cursor = 0;
        for (region, part) in self.ranges.iter().enumerate() {
            let code = part.code.clone();
            let flow = vm.run_statements(&self.body[cursor..code.start], env, true)?;
            if !matches!(flow, Flow::Next) {
                return Ok(flow);
            }
            let begin = vm.document.nodes.len();
            cursor = code.end;
            let cost = match vm.region_skip.as_ref() {
                Some(costs) => {
                    let Some(cost) = costs[region]
                        .as_ref()
                        .filter(|cost| cost.checked(vm).is_some())
                        .cloned()
                    else {
                        let flow = vm.run_statements(&self.body[code], env, true)?;
                        if !matches!(flow, Flow::Next) {
                            return Ok(flow);
                        }
                        continue;
                    };
                    vm.budget.charge(self.body[code.start].at, 0, 0)?;
                    (*cost).clone().apply(vm);
                    cost
                }
                None => {
                    let meter = crate::cache::Meter::start(vm);
                    let flow = vm.run_statements(&self.body[code], env, true)?;
                    if !matches!(flow, Flow::Next) {
                        return Ok(flow);
                    }
                    let Some(cost) = meter.cost(vm) else {
                        // Unexpected effects invalidate this binding. The
                        // original stream is still intact at this point.
                        vm.region_slots.clear();
                        return vm.run_statements(&self.body[cursor..], env, true);
                    };
                    Arc::new(cost)
                }
            };
            vm.region_slots.push(Slot {
                region,
                emitted: begin..vm.document.nodes.len(),
                insert: usize::MAX,
                replace: 0,
                cost,
            });
        }
        vm.run_statements(&self.body[cursor..], env, true)
    }
}
