//! Retain one immutable scene and its original SVG. Only the matrices of
//! independently painted groups can vary. Anything not proved here replays.
use super::*;
use crate::{
    ir::{
        walk::{self, Item},
        Directive, Expr, ExprKind as E, Field, Op, StmtKind as S,
    },
    runtime::Budget,
    svg, Env, Value,
};
use std::ops::Range;

#[cfg(test)]
mod tests;

const MAX_PLAN_BYTES: usize = 256 << 10;

type Clock = (String, Expr);

fn clock(stmt: &crate::ir::Stmt) -> Option<Clock> {
    let S::Declare {
        mutable: false,
        bindings,
    } = &stmt.kind
    else {
        return None;
    };
    let [(id, Some(expr))] = bindings.as_slice() else {
        return None;
    };
    let E::Get(call, key, false) = &expr.kind else {
        return None;
    };
    let E::Call(f, args, false) = &call.kind else {
        return None;
    };
    let [input, opts] = args.as_slice() else {
        return None;
    };
    let literal = match &opts.kind {
        E::Num(_) => true,
        E::Object(fields) => fields.iter().all(|(k, v)| {
            matches!(k.as_ref().map(|k| &k.kind), Some(E::Str(_)))
                && matches!(v.kind, E::Num(_) | E::Bool(_))
        }),
        _ => false,
    };
    let name = id.ident()?;
    (literal
        && matches!(&key.kind, E::Str(k) if k.as_ref() == "progress")
        && f.ident() == Some("timeline")
        && input.ident() == Some("time"))
    .then(|| (name.to_owned(), expr.clone()))
}

struct Slot {
    expr: Expr,
    captures: Box<[(String, f64)]>,
    xml: usize,
    child: usize,
    span: Range<usize>,
    other_chars: usize,
}

#[derive(Default)]
pub(crate) struct Plan {
    clock: Option<Clock>,
    slots: Vec<Slot>,
    captures_size: usize,
    steps: usize,
    allocated: usize,
    output: usize,
}

impl Plan {
    fn input(&self, key: &str) -> bool {
        key == "time" || self.clock.as_ref().is_some_and(|(name, _)| name == key)
    }

    pub(crate) fn start(vm: &Execution, program: &crate::Program) -> Option<Box<Self>> {
        let unit = program.entry();
        let c = &unit.contracts;
        let opts = &vm.options;
        let binding = &vm.binding;
        if binding.replaying
            || binding.kernel.is_some()
            || binding.regions.is_some()
            || binding.facts.motion_shadow.is_some()
            || !crate::runtime::binding_state::can_specialize(opts)
            || opts.cache.is_some()
            || opts.module_root.is_some()
            || opts.snapshots
            || opts.check
            || opts.strict_verification
            || vm.trace.on_event.is_some()
            || vm.trace.on_expansion.is_some()
            || !unit.imports.is_empty()
            || !unit.exports.is_empty()
            || program.sources().len() != 1
            || !c.claims.is_empty()
            || !c.requires.is_empty()
            || !c.annotations.is_empty()
        {
            return None;
        }
        let plan = Box::new(Self {
            clock: unit.block.code.iter().find_map(clock),
            ..Self::default()
        });
        let shadows = |name: &str| plan.input(name) || name == "timeline";
        if plan.bytes() > MAX_PLAN_BYTES || c.params.iter().any(|p| shadows(&p.name)) {
            return None;
        }
        // Count occurrences, not source offsets: offsets in linked IR are
        // diagnostic metadata, and may coincide. Every use outside a named
        // transform (including an alias, default, closure or branch) vetoes.
        let mut reads = 0;
        let mut covered = usize::from(plan.clock.is_some());
        let mut clocks = 0;
        let mut declarations = 0;
        let mut stack = vec![];
        walk::block(&mut stack, &unit.block);
        let safe = walk::walk(stack, |item| {
            match item {
                Item::S(s) => match &s.kind {
                    S::Declare {
                        mutable: false,
                        bindings,
                    } => {
                        for (target, _) in bindings {
                            if let Some(id) = target.ident() {
                                if matches!(id, "time" | "timeline") {
                                    return false;
                                }
                                declarations += usize::from(plan.input(id));
                            }
                        }
                    }
                    S::Function { name, .. } if shadows(name) => return false,
                    S::Setting(kind, ..) if *kind != Directive::Duration => return false,
                    S::Raw(_) | S::Seed(_) | S::Declare { .. } => return false,
                    S::Element(tag, fields, _) if tag == "g" => {
                        for expr in fields.iter().filter_map(|f| dynamic(vm, f)) {
                            let safe = walk::walk(vec![Item::E(expr)], |item| {
                                let Item::E(e) = item else { return false };
                                if let E::Id(k) = &e.kind {
                                    covered += usize::from(plan.input(k));
                                }
                                !matches!(e.kind, E::Fragment(_))
                            });
                            if !safe {
                                return false;
                            }
                        }
                    }
                    S::Element(tag, ..)
                        if matches!(tag.as_str(), "image" | "feImage" | "audio" | "video") =>
                    {
                        return false
                    }
                    _ => {}
                },
                Item::E(e) => match &e.kind {
                    E::Id(k)
                        if matches!(
                            k.as_str(),
                            "getCTM"
                                | "getLocalMatrix"
                                | "state"
                                | vela_stdlib::binding::INPUT
                                | "viewport"
                                | "keyframes"
                                | "println"
                        ) =>
                    {
                        return false
                    }
                    E::Id(k) if k == "timeline" => clocks += 1,
                    E::Id(k) if plan.input(k) => reads += 1,
                    E::Lambda(name, ..) if shadows(name) => return false,
                    E::Assign(..) | E::Update(..) | E::Fragment(_) | E::New(..) => return false,
                    _ => {}
                },
            }
            true
        });
        (safe
            && declarations == usize::from(plan.clock.is_some())
            && clocks == declarations
            && covered == reads
            && reads != 0)
            .then_some(plan)
    }

    pub(crate) fn bytes(&self) -> usize {
        size_of::<Self>()
            + self.slots.capacity() * size_of::<Slot>()
            + self.captures_size
            + self.clock.as_ref().map_or(0, |(key, _)| key.capacity())
    }

    fn capture(&mut self, vm: &Execution, expr: &Expr, env: &Env, node: &Element) -> Option<()> {
        let field = node.fields.get("transform")?;
        if vm.document.parents.len() != 1
            || node.namespace != svg::SVG
            || field.overrides != 0
            || field.kind != "named"
            || node.attrs.contains_key("id")
            || node.attrs.contains_key("xml:id")
        {
            return None;
        }
        let E::Call(f, args, false) = &expr.kind else {
            return None;
        };
        let name = f.ident()?;
        if !matches!(name, "rotate" | "translate" | "scale")
            || !matches!(env.get(name, expr.at).ok()?, Value::Native(k) if k == name)
        {
            return None;
        }

        // Captures are per emission, even for identical sites in a macro.
        // Never retain a lexical cell, a collection or a second tree.
        let mut captures = Vec::new();
        let ok = walk::walk(args.iter().map(Item::E).collect(), |item| {
            let Item::E(e) = item else { return false };
            match &e.kind {
                E::Id(k) if self.input(k) => true,
                E::Id(k) => {
                    let Ok(Value::Num(n)) = env.get(k, e.at) else {
                        return false;
                    };
                    self.captures_size += size_of::<(String, f64)>() + k.len();
                    if !n.is_finite() || self.bytes() > MAX_PLAN_BYTES {
                        return false;
                    }
                    captures.push((k.clone(), n));
                    true
                }
                E::Num(n) => n.is_finite(),
                E::Group(_)
                | E::Unary(Op::Add | Op::Sub, _)
                | E::Binary(Op::Add | Op::Sub | Op::Mul | Op::Div, ..) => true,
                _ => false,
            }
        });
        if !ok {
            return None;
        }
        let chars = svg::validation_chars(node);
        let (steps, allocated) = svg::validation_cost(chars);
        let len = node.attrs.get("transform")?.len();
        self.steps += steps;
        self.allocated += allocated;
        self.output += len;
        self.slots.push(Slot {
            expr: expr.clone(),
            captures: captures.into_boxed_slice(),
            xml: vm.document.nodes.len(),
            child: 0,
            span: 0..0,
            other_chars: chars.checked_sub(len)?,
        });
        (self.bytes() <= MAX_PLAN_BYTES).then_some(())
    }

    pub(super) fn spans<'a>(
        &'a mut self,
        root: &'a Element,
    ) -> impl FnMut(&Element, Range<usize>) + 'a {
        let mut slots = self.slots.iter_mut().peekable();
        move |node, span| {
            if let Some(slot) = slots.peek_mut() {
                if root
                    .children
                    .get(slot.xml)
                    .is_some_and(|n| std::ptr::eq(n, node))
                {
                    slot.span = span;
                    slots.next();
                }
            }
        }
    }

    pub(crate) fn finish(
        mut self: Box<Self>,
        vm: &Execution,
        program: &crate::ir::Program,
        template: &Template,
    ) -> Option<Box<Self>> {
        if self.slots.is_empty()
            || vm.random.random_calls != 0
            || vm.verification.guarded
            || vm.cache.replayed != 0
            || !vm.host.stdout.is_empty()
            || !vm.trace.warnings.is_empty()
            || template.document.is_some()
            || !template.motions.is_empty()
            || !vm.region_slots.is_empty()
            || !vm.binding.resources.is_empty()
            || !has_headroom(vm, vm.budget.node_count)
        {
            return None;
        }
        let [root] = vm.document.nodes.as_slice() else {
            return None;
        };
        if root.name != "svg" || root.attrs.contains_key("id") || root.attrs.contains_key("xml:id")
        {
            return None;
        }
        let [top] = template.scene.nodes.as_ref() else {
            return None;
        };
        let NodeKind::Group(children) = &top.kind else {
            return None;
        };
        let mut painted = root
            .children
            .iter()
            .enumerate()
            .filter(|(_, n)| graphics(n))
            .enumerate();
        for slot in &mut self.slots {
            let (child, (_, node)) = painted.find(|(_, (i, _))| *i == slot.xml)?;
            let scene = children.get(child)?;
            if node.name != "g"
                || node.file != 0
                || node.fields.get("transform")?.value != slot.expr.at
                || scene.origin != program.byte(node.at)
                || !matches!(scene.kind, NodeKind::Group(_))
                || scene.id.is_some()
                || template.svg.is_some() && slot.span.is_empty()
            {
                return None;
            }
            slot.child = child;
        }
        // An accepted numeric expression has fixed evaluation cost. Only
        // validation and emitted bytes vary with a matrix's decimal spelling.
        self.steps = vm.budget.steps.checked_sub(self.steps)?;
        self.allocated = vm.budget.allocated.checked_sub(self.allocated)?;
        self.output = vm.budget.output_bytes.checked_sub(self.output)?;
        Some(self)
    }

    pub(crate) fn sample(
        &self,
        instance: &Instance,
        at: Time,
        cancel: &CancelToken,
        stats: &mut Stats,
    ) -> Option<Pose> {
        let template = instance.retained();
        let mut vm = Execution::new(Options::default());
        let token = cancel.clone();
        vm.budget.cancel = Some(Box::new(move || Ok(token.is_cancelled())));
        let env = vm.globals.clone();
        env.define("time", Value::Num(at.seconds()), false);
        if let Some((name, expr)) = &self.clock {
            let Value::Num(n) = vm.eval(expr, &env).ok()? else {
                return None;
            };
            env.define(name, Value::Num(n), false);
        }
        let mut budget = Budget {
            steps: self.steps,
            allocated: self.allocated,
            output_bytes: self.output,
            limits: instance.options.limits.clone(),
            ..Budget::default()
        };
        let mut scene = template.at(at, cancel).ok()?;
        let NodeKind::Group(children) =
            &mut Arc::<[Node]>::make_mut(&mut scene.nodes).first_mut()?.kind
        else {
            return None;
        };
        let children = Arc::<[Node]>::make_mut(children);
        let mut svg = template.svg.as_ref().map(|bytes| {
            Vec::with_capacity((bytes.len() + 6 * 25 * self.slots.len()).min(budget.limits.output))
        });
        let mut cursor = 0;
        for slot in &self.slots {
            cancel.check().ok()?;
            let local = Env::new(Some(env.clone()));
            for (key, value) in &slot.captures {
                local.define(key, Value::Num(*value), false);
            }
            let pos = slot.expr.at;
            let Value::Matrix(matrix) = vm.eval(&slot.expr, &local).ok()? else {
                return None;
            };
            let text = matrix.svg(pos).ok()?;
            let (steps, size) = svg::validation_cost(slot.other_chars + text.len());
            budget.charge(pos, steps, size).ok()?;
            budget.output_bytes = budget.output_bytes.checked_add(text.len())?;
            if budget.output_bytes > budget.limits.output {
                return None;
            }
            svg::validation::validate_transform(&text, pos).ok()?;
            children.get_mut(slot.child)?.transform = transform(&text, pos).ok()?;
            if let Some(buf) = &mut svg {
                let source = template.svg.as_deref()?;
                buf.extend_from_slice(source.get(cursor..slot.span.start)?);
                buf.extend_from_slice(text.as_bytes());
                cursor = slot.span.end;
            }
        }
        if let Some(buf) = &mut svg {
            buf.extend_from_slice(template.svg.as_deref()?.get(cursor..)?);
            if buf.len() > budget.limits.output {
                return None;
            }
        }
        scene.validate().ok()?;
        cancel.check().ok()?;
        stats.add("retimed_transforms", self.slots.len() as u64);
        Some(Pose {
            scene,
            svg: svg.map(Into::into),
        })
    }
}

fn dynamic<'a>(vm: &Execution, field: &'a Field) -> Option<&'a Expr> {
    match field {
        Field::Named(k, _, expr) if k == "transform" && vm.binding.deps(0, expr.at).time() => {
            Some(expr)
        }
        _ => None,
    }
}

impl Execution {
    pub(crate) fn capture_transform(&mut self, fields: &[Field], env: &Env, node: &Element) {
        if let Some(mut plan) = self.document.retime.take() {
            for expr in fields.iter().filter_map(|f| dynamic(self, f)) {
                if plan.capture(self, expr, env, node).is_none() {
                    return;
                }
            }
            self.document.retime = Some(plan);
        }
    }
}
