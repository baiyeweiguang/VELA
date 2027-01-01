//! One request, one register file. Branches and selected values are lazy.
//! The reference and batch paths use exactly the same scalar kernels.
use super::*;
use crate::scene::columns::Material;
use crate::scene::{
    Bindings, CancelToken, Geometry, Node, NodeKind, Scene, Stats, Time, View, IDENTITY,
};
use cache::{Counters, Inputs, BATCH};
const _: () = assert!(BATCH == crate::ir::pages::PAGE);
use specialize::Scratch;
use std::{collections::HashSet, sync::Arc};

mod map;
mod nodes;
pub(super) use map::MapMemo;
use nodes::Nodes;
mod region;
#[cfg(test)]
mod region_tests;

#[derive(Clone, Copy)]
struct Computed {
    value: Value,
    reads: Dependencies,
    epoch: u64,
}

struct Registers<'a> {
    folds: &'a [crate::runtime::numeric::Fold],
    prefixes: Vec<Vec<Vec<f64>>>,
    iterations: u64,
    native: u64,
    code: &'a [Inst],
    values: Vec<Option<Computed>>,
    epochs: [u64; 33],
    epoch: u64,
    specialize: bool,
    ops: u64,
    cancel: &'a CancelToken,
}

impl<'a> Registers<'a> {
    fn new(
        code: &'a [Inst],
        folds: &'a [crate::runtime::numeric::Fold],
        cancel: &'a CancelToken,
        specialize: bool,
    ) -> Self {
        Self {
            folds,
            prefixes: vec![vec![]; folds.len()],
            iterations: 0,
            native: 0,
            code,
            values: vec![None; code.len()],
            epochs: [0; 33],
            epoch: 0,
            specialize,
            ops: 0,
            cancel,
        }
    }

    fn arguments(&mut self, port: &Port, inputs: &Inputs) -> Result<(Coordinates, Dependencies)> {
        let mut args = [0.; 4];
        let mut reads = 0;
        for (out, &r) in args.iter_mut().zip(&port.args) {
            let val = self.read(r, inputs)?;
            *out = val.value.scalar();
            reads |= val.reads;
        }
        Ok((args, reads))
    }

    fn material(
        &mut self,
        draw: &Draw,
        inputs: &Inputs,
        at: usize,
    ) -> Result<(Material, Dependencies)> {
        let mut reads = 0;
        let mut get = |r| {
            let v = self.read(r, inputs)?;
            reads |= v.reads;
            Ok::<_, Error>(v.value)
        };
        let fill = draw
            .fill
            .map(&mut get)
            .transpose()?
            .map_or([0, 0, 0, 255], Value::color);
        let stroke = if let Some(r) = draw.stroke {
            let c = get(r)?.color();
            let width = draw
                .width
                .map(&mut get)
                .transpose()?
                .map_or(1., Value::scalar);
            if width < 0. {
                return Err(Error::new(
                    "E_SCENE",
                    "Invalid stroke width, miter limit or dash pattern",
                    at,
                ));
            }
            Some((c, width))
        } else {
            None
        };
        let opacity = draw
            .pose
            .opacity
            .map(get)
            .transpose()?
            .map_or(1., Value::scalar)
            .clamp(0., 1.);
        Ok((
            Material {
                fill,
                stroke,
                opacity,
            },
            reads,
        ))
    }
    fn charge(&mut self, at: usize) -> Result<()> {
        self.ops += 1;
        if self.ops.is_multiple_of(1024) {
            self.cancel.check()?;
            if self.ops > MAX_OPS {
                return Err(Error::new(
                    "E_LIMIT",
                    "Expression evaluation budget exhausted",
                    at,
                ));
            }
        }
        Ok(())
    }

    // One file-level assignment can produce several consecutive registers.
    // Keep the loop's scratch space off the recursive scalar read path.
    #[inline(never)]
    fn read_fold(&mut self, id: Reg, plan: usize, out: usize, inputs: &Inputs) -> Result<Computed> {
        let op = &self.code[id];
        // A draw cursor can never change a fold's captures. Even with
        // specialization disabled, all outputs share a single execution.
        if self.values[id].is_none() {
            self.charge(op.at)?;
            let mut reads = 0;
            for &r in &op.args {
                reads |= self.read(r, inputs)?.reads;
            }
            // SSA inputs always precede the entire output range. Read the
            // captured slots directly instead of copying a second register file.
            let (before, outputs) = self.values.split_at_mut(id - out);
            let args = op.args.iter().map(|&r| before[r].unwrap().value.scalar());
            let (work, iterations, native) = self.folds[plan].run(
                args,
                op.at,
                self.cancel,
                MAX_OPS.saturating_sub(self.ops),
                &mut self.prefixes[plan],
                |index, v| {
                    outputs[index] = Some(Computed {
                        value: Value::Scalar(v),
                        reads,
                        epoch: 0,
                    });
                },
            )?;
            self.ops += work;
            self.iterations += iterations;
            if native {
                self.native += iterations;
            }
        }
        // A sibling result may be non-finite yet never selected.
        let result = self.values[id].unwrap();
        if !result.value.scalar().is_finite() {
            return Err(Error::new(
                "E_NUMERIC",
                "Non-finite scene expression",
                op.at,
            ));
        }
        Ok(result)
    }

    fn read(&mut self, id: Reg, inputs: &Inputs) -> Result<Computed> {
        let op = &self.code[id];
        if let Op::Fold(plan, out) = op.op {
            return self.read_fold(id, plan, out, inputs);
        }
        // A loop-invariant value retains its register until its innermost
        // dependency advances. No lifting out of an unselected branch.
        let epoch = if self.specialize {
            let level = 128 - (op.deps >> INDEX).leading_zeros() as usize;
            self.epochs[level]
        } else {
            self.epoch
        };
        if let Some(value) = self.values[id] {
            if value.epoch == epoch {
                return Ok(value);
            }
        }
        self.charge(op.at)?;
        let mut reads = 0;
        let mut get = |reg| -> Result<Value> {
            let val = self.read(reg, inputs)?;
            reads |= val.reads;
            Ok(val.value)
        };
        let args = &op.args;
        let value = match op.op {
            Op::Fold(..) => unreachable!(),
            Op::Scan(plan, out) => {
                // The first argument schedules the recurrence exactly once.
                get(args[0])?;
                let offset = (get(args[1])?.scalar() - get(args[2])?.scalar()) as usize;
                let value = self.prefixes[plan][out].get(offset).ok_or_else(|| {
                    Error::new("E_NUMERIC", "Scan requires ordinary evaluation", op.at)
                })?;
                Value::Scalar(*value)
            }
            Op::Literal(v) => v,
            Op::Input(slot) => {
                reads = 1u128 << slot;
                inputs[slot as usize]
            }
            Op::Kernel(Kernel::Select) => {
                let yes = get(args[0])? == Value::Flag(true);
                get(args[if yes { 1 } else { 2 }])?
            }
            Op::Kernel(k) => {
                let mut values = [Value::Scalar(0.); 2];
                for (&arg, out) in args.iter().zip(&mut values) {
                    *out = get(arg)?;
                }
                kernel(k, values)
            }
        };
        if matches!(value,Value::Scalar(x) if !x.is_finite()) {
            return Err(Error::new(
                "E_NUMERIC",
                "Non-finite scene expression",
                op.at,
            ));
        }
        let val = Computed {
            value,
            reads,
            epoch,
        };
        self.values[id] = Some(val);
        Ok(val)
    }
}

fn kernel(k: Kernel, [a, b]: [Value; 2]) -> Value {
    use crate::ir::Op::{Eq, Ge, Gt, Le, Lt, Ne};
    use Kernel::*;
    use Value::*;
    match k {
        Not => Flag(a == Flag(false)),
        Binary(Eq) => Flag(a == b),
        Binary(Ne) => Flag(a != b),
        Binary(Lt) => Flag(a.scalar() < b.scalar()),
        Binary(Gt) => Flag(a.scalar() > b.scalar()),
        Binary(Le) => Flag(a.scalar() <= b.scalar()),
        Binary(Ge) => Flag(a.scalar() >= b.scalar()),
        _ => Scalar(math(k, a.scalar(), b.scalar())),
    }
}

use crate::runtime::numeric::map::math;

const MAX_STEPS: usize = 1_000_000;
const MAX_NODES: usize = 100_000;
pub(super) const MAX_OPS: u64 = 32_000_000;

struct Machine<'a> {
    regs: Registers<'a>,
    inputs: Inputs,
    cache: &'a DrawCache,
    counts: Counters,
    colors: HashSet<Color>,
    last_color: Option<Color>,
    remaining: usize,
    nodes_left: usize,
    region: Option<region::Region<'a>>,
    skipped: region::Cost,
}

/// Fold a reference-free block with the same lazy register evaluator as a
/// dynamic draw. Invalid expressions stay on the diagnostic execution path.
pub(super) fn fold_page(code: &[Inst], block: &Block) -> Option<crate::scene::columns::Page> {
    use crate::scene::columns::Page;
    let cancel = CancelToken::default();
    let mut regs = Registers::new(code, &[], &cancel, true);
    let inputs = [Value::Scalar(0.); 128];
    let mut page = None;
    for (i, (at, item)) in block.iter().enumerate() {
        let Item::Draw(draw) = item else { return None };
        let port = &draw.geometry;
        let (args, _) = regs.arguments(port, &inputs).ok()?;
        port.shape.geometry(args).validate(*at).ok()?;
        let (material, _) = regs.material(draw, &inputs, *at).ok()?;
        let leaf = page.get_or_insert_with(|| Page::new(port.shape, args, material, *at));
        leaf.put_geometry(i, port.shape, args, None);
        leaf.put_material(i, material, *at);
    }
    let mut page = page?;
    page.ops = regs.ops.try_into().ok()?;
    Some(page)
}

impl DrawKernel {
    /// Without a view, instantiate the complete scene. Partial results only
    /// cover the global cells in the requested viewport and rectangle.
    pub fn instantiate(
        &self,
        bindings: &Bindings,
        at: Time,
        cache: &DrawCache,
        cancel: &CancelToken,
        stats: &mut Stats,
        view: Option<View>,
    ) -> Result<Scene> {
        cancel.check()?;
        let mut inputs = [Value::Scalar(0.); 128];
        inputs[0] = Value::Scalar(at.normalized()?.seconds());
        // File inputs, including their domains, have already been checked
        // by the same binder that populated the generic register environment.
        for (id, param) in self.params.iter().enumerate().skip(1) {
            inputs[id] = Value::Scalar(bindings.get(&param.name).copied().unwrap_or(param.default));
        }
        // A closed page has a known cardinality and its work is precharged.
        // Dynamic expansion still has a tighter guard before VM replay.
        let node_budget = self.node_limit.min(if self.pages.is_some() {
            MAX_STEPS
        } else {
            MAX_NODES
        });
        let mut m = Machine {
            regs: Registers::new(&self.code, &self.folds, cancel, cache.enabled),
            inputs,
            cache,
            counts: Counters::default(),
            colors: HashSet::new(),
            last_color: None,
            remaining: MAX_STEPS,
            nodes_left: node_budget,
            region: None,
            skipped: region::Cost::default(),
        };
        let size = [m.scalar(self.size[0])?, m.scalar(self.size[1])?];
        for (&extent, &slot) in size.iter().zip(&self.size) {
            if extent <= 0. {
                return Err(Error::new(
                    "E_SCENE",
                    "Expected a positive scene size",
                    self.code[slot].at,
                ));
            }
        }
        if let Some((viewport, roi)) = view {
            let [w, h] = viewport.unwrap_or_else(|| size.map(|n| n.ceil() as u32));
            let spec = crate::scene::FrameSpec {
                at,
                viewport_px: [w, h],
                roi_px: Some(roi),
            };
            let bounds = crate::raster::cell_bounds(spec.region()?);
            if self.may_prune(bindings)
                && (bounds[0] > 0 || bounds[1] > 0 || bounds[2] < w || bounds[3] < h)
            {
                let scale = [w as f64 / size[0], h as f64 / size[1]];
                // Preserve the planner's device transform and determinant checks.
                if (scale[0] * scale[1]).is_finite() {
                    m.region = Some(region::Region::new(
                        bounds,
                        scale,
                        self.region_offset,
                        &self.code,
                        &m.inputs,
                        cancel,
                    ));
                }
            }
        }
        let scene = Scene {
            size,
            nodes: match &self.pages {
                Some(pages) => {
                    let c = &pages.columns;
                    let n = c.len();
                    let limit = m.nodes_left.min(m.remaining);
                    if n > limit {
                        return Err(Error::new(
                            "E_LIMIT",
                            "Too many scene nodes",
                            c.draw(limit).0,
                        ));
                    }
                    m.nodes_left -= n;
                    m.remaining -= n;
                    m.skipped.nodes = n;
                    m.skipped.steps = n;
                    m.counts.hits = n as u64;
                    m.counts.reused_pages = n.div_ceil(BATCH) as u64;
                    m.counts.changed = if c.parent().is_some() {
                        c.changes().len()
                    } else {
                        n
                    } as u64;
                    c.clone().into()
                }
                None => m.collect(&self.entry)?,
            },
        };
        scene.validate()?;
        cancel.check()?;
        if m.regs.iterations > 0 {
            stats.add("numeric_loop_iterations", m.regs.iterations);
        }
        if m.regs.native > 0 {
            stats.add("native_loop_iterations", m.regs.native);
        }
        let scanned = m
            .regs
            .prefixes
            .iter()
            .filter_map(|v| v.first())
            .map(Vec::len)
            .sum::<usize>();
        if scanned != 0 {
            stats.add("scan_rows", scanned as u64);
        }
        let c = m.counts;
        for (key, value) in [
            ("program_ops", m.regs.ops),
            (
                "scene_steps",
                (MAX_STEPS - m.remaining - m.skipped.steps) as u64,
            ),
            ("scene_steps_skipped", m.skipped.steps as u64),
            (
                "scene_nodes_evaluated",
                (node_budget - m.nodes_left - m.skipped.nodes) as u64,
            ),
            ("scene_nodes_skipped", m.skipped.nodes as u64),
            ("region_ranges", m.region.as_ref().map_or(0, |r| r.ranges)),
            ("region_ops", m.region.as_ref().map_or(0, |r| r.ops)),
            ("packed_geometry_pages", c.packed_pages),
            ("math_kernel_ops", c.math_ops),
            ("math_kernel_builds", c.math_builds),
            ("math_kernel_runs", c.math_runs),
            ("math_kernel_batches", c.math_batches),
            ("math_native_batches", c.native_batches),
            ("math_kernel_fallbacks", c.math_fallbacks),
            ("geometry_instances_built", c.built),
            ("geometry_hits", c.hits),
            ("geometry_unique_bytes", c.bytes),
            ("paint_updates", c.paints),
            ("specialized_instances", c.specialized),
            ("column_hits", c.columns),
            ("changed_rows", c.changed),
            ("map_rows_visited", c.affected),
            ("scene_pages_reused", c.reused_pages),
        ] {
            stats.add(key, value);
        }
        Ok(scene)
    }
}

impl Machine<'_> {
    fn scalar(&mut self, r: Reg) -> Result<f64> {
        Ok(self.regs.read(r, &self.inputs)?.value.scalar())
    }
    fn option(&mut self, r: Option<Reg>, default: f64) -> Result<f64> {
        r.map_or(Ok(default), |id| self.scalar(id))
    }
    fn opacity(&mut self, pose: &Pose) -> Result<f64> {
        // As in scene::lower, reject non-finite values before clamping.
        Ok(self.option(pose.opacity, 1.)?.clamp(0., 1.))
    }
    fn remember(&mut self, m: Material) {
        for c in std::iter::once(m.fill).chain(m.stroke.map(|s| s.0)) {
            if self.last_color != Some(c) {
                self.last_color = Some(c);
                if self.colors.insert(c) {
                    self.cache.paint(c, &mut self.counts);
                }
            }
        }
    }
    fn block(&mut self, items: &Block, nodes: &mut Nodes) -> Result<()> {
        for (at, item) in items {
            let at = *at;
            self.step(at)?;
            match item {
                Item::If(r, yes, no) => {
                    let selected = self.regs.read(*r, &self.inputs)?.value == Value::Flag(true);
                    self.block(if selected { yes } else { no }, nodes)?;
                }
                Item::Group(pose, body) => {
                    self.reserve(1, at)?;
                    let opacity = self.opacity(pose)?;
                    let children = self.collect(body)?;
                    nodes.push(Node {
                        id: None,
                        origin: at,
                        transform: IDENTITY,
                        opacity,
                        clip: None,
                        kind: NodeKind::Group(children),
                    });
                }
                Item::Loop(slot, lo, hi, body) => {
                    let start = self.integer(*lo)?;
                    let end = self.integer(*hi)?;
                    if body.is_empty() {
                        continue;
                    }
                    if end - start > self.remaining as i64 {
                        return Err(Error::new(
                            "E_LIMIT",
                            "Loop exceeds remaining work budget",
                            at,
                        ));
                    }
                    // Keep the original batch guard and visit surviving runs
                    // in source order, including across nested groups.
                    let mut run = |m: &mut Self, range: std::ops::Range<i64>| -> Result<()> {
                        if m.cache.enabled && end - start >= 8 {
                            if let [(origin, Item::Draw(d))] = body.as_slice() {
                                if (range.end - range.start).max(0) as usize <= m.nodes_left
                                    && (range.end - range.start).max(0) as usize <= m.remaining / 2
                                {
                                    return m.map(*slot, range, d, *origin, nodes);
                                }
                            }
                        }
                        for index in range {
                            m.step(at)?;
                            m.advance(*slot, index);
                            m.block(body, nodes)?;
                        }
                        Ok(())
                    };
                    let mut cursor = start;
                    if let Some(region) = &mut self.region {
                        let mut skips = Vec::new();
                        region.plan(*slot, start..end, body, &mut skips)?;
                        for (range, cost) in skips {
                            run(self, cursor..range.start)?;
                            cursor = range.start;
                            // If a limit might be reached, replay from here
                            // so the regular evaluator reports its exact site.
                            if cost.steps > self.remaining || cost.nodes > self.nodes_left {
                                break;
                            }
                            self.remaining -= cost.steps;
                            self.nodes_left -= cost.nodes;
                            self.skipped += cost;
                            cursor = range.end;
                        }
                    }
                    run(self, cursor..end)?;
                }
                Item::Draw(draw) => {
                    let row = self.geometry(&draw.geometry, at)?;
                    nodes.push(self.draw(draw, at, row.geometry)?);
                }
            }
        }
        Ok(())
    }
    fn reserve(&mut self, n: usize, at: usize) -> Result<()> {
        self.nodes_left = self
            .nodes_left
            .checked_sub(n)
            .ok_or_else(|| Error::new("E_LIMIT", "Too many scene nodes", at))?;
        Ok(())
    }
    fn step(&mut self, at: usize) -> Result<()> {
        if self.remaining == 0 {
            return Err(Error::new("E_LIMIT", "Scene work budget exhausted", at));
        }
        self.remaining -= 1;
        if self.remaining.is_multiple_of(64) {
            self.regs.cancel.check()?;
        }
        Ok(())
    }
    fn integer(&mut self, r: Reg) -> Result<i64> {
        let x = self.scalar(r)?;
        region::integer(x).ok_or_else(|| {
            Error::new(
                "E_RANGE",
                "Expected a lossless integer loop bound",
                self.regs.code[r].at,
            )
        })
    }
    fn advance(&mut self, slot: usize, index: i64) {
        self.regs.epoch += 1;
        self.regs.epochs[slot - INDEX + 1] = self.regs.epoch;
        self.inputs[slot] = Value::Scalar(index as f64);
        if let Some(region) = &mut self.region {
            region.advance(slot, index);
        }
    }

    fn geometry(&mut self, port: &Port, at: usize) -> Result<cache::Row> {
        self.cache
            .geometry(port, &self.inputs, at, &mut self.counts, |_| {
                self.regs.arguments(port, &self.inputs)
            })
    }

    fn material(&mut self, draw: &Draw, at: usize) -> Result<(Material, Dependencies)> {
        let result = self.regs.material(draw, &self.inputs, at)?;
        self.remember(result.0);
        Ok(result)
    }
    fn draw(&mut self, d: &Draw, at: usize, geometry: Arc<Geometry>) -> Result<Node> {
        let (material, _) = self.material(d, at)?;
        self.reserve(1, at)?;
        Ok(material.node(at, geometry))
    }
}
