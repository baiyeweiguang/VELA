//! Execute counted, straight-line numeric loops on a local register file.
//! One ordinary iteration validates lexical scopes, call depth and the
//! invariant resource cost. A failed guard leaves the interpreter in charge.
use super::{lower, MathFn, Op};
use crate::{
    ir::{ExprKind as E, Op as Operator, Stmt, StmtKind as S},
    Env, Execution, Result, Target, Value,
};
use std::{collections::HashMap, sync::Arc};

// The lowerer emits at most 256 slots. Constants and numeric captures are
// initialized once, and only changing instructions enter the dispatch loop.
type Reg = u8;
#[cfg(feature = "scene")]
mod fold;
mod function;
mod jit;
#[cfg(feature = "scene")]
pub(in crate::runtime) use fold::Fold;
pub(super) use function::Dispatch;
pub(in crate::runtime) use jit::{Map, MapSite};
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize)]
enum Instruction {
    Add(Reg, Reg, Reg),
    Sub(Reg, Reg, Reg),
    Mul(Reg, Reg, Reg),
    Div(Reg, Reg, Reg),
    Rem(Reg, Reg, Reg),
    Neg(Reg, Reg),
    Binary(Operator, Reg, Reg, Reg),
    Select(Reg, Reg, Reg, Reg),
    Math(Reg, Reg),
    Copy(Reg, Reg),
}

impl Instruction {
    fn arithmetic(dst: Reg, op: &Op) -> Option<Self> {
        use Operator::*;
        Some(match *op {
            Op::Select(c, x, y) => Self::Select(dst, c as Reg, x as Reg, y as Reg),
            Op::Neg(x) => Self::Neg(dst, x as Reg),
            Op::Binary(op, x, y) => {
                let (x, y) = (x as Reg, y as Reg);
                match op {
                    Add => Self::Add(dst, x, y),
                    Sub => Self::Sub(dst, x, y),
                    Mul => Self::Mul(dst, x, y),
                    Div => Self::Div(dst, x, y),
                    Rem => Self::Rem(dst, x, y),
                    _ => Self::Binary(op, dst, x, y),
                }
            }
            _ => return None,
        })
    }
}

pub(in crate::runtime) struct LoopPlan {
    counter: String,
    count: usize,
    stride: f64,
    values: [f64; 256],
    code: Arc<[Instruction]>,
    maths: Arc<[(MathFn, Vec<usize>)]>,
    writes: Vec<(String, Reg)>,
}

impl Execution {
    pub(in crate::runtime) fn numeric_loop(
        &self,
        stmt: &Stmt,
        env: &Env,
        visual: bool,
    ) -> Option<Box<LoopPlan>> {
        // A host callback on a public Execution can observe every charge. A bound
        // scene polls a cancellation token, as in the numeric draw kernels.
        if !self.options.numeric
            || self.options.steps
            || self.options.observe
            || self.trace.on_expansion.is_some()
            || self.budget.sample_scratch != 0
            || !self.verification.types.is_empty()
            || self.budget.cancel.is_some()
                && !(self.target == Target::Scene && self.binding.bound())
        {
            return None;
        }
        let induction = stmt.counted()?;
        let name = induction.target.ident()?;
        let (body, right) = (induction.body, induction.end);
        let first = env.lookup(name)?.1.as_num()?;
        let end = match &right.kind {
            E::Num(n) => *n,
            E::Unary(Operator::Sub, x) => match x.kind {
                E::Num(n) => -n,
                _ => return None,
            },
            E::Id(id) if id != name => env.lookup(id)?.1.as_num()?,
            _ => return None,
        };
        let count = induction.trips(first, end)?;
        if count < 8 {
            return None;
        }
        let inline = !visual
            || (self.target == Target::Scene
                && self.binding.bound()
                && !crate::cache::enabled(self));
        if !inline
            && body
                .code
                .iter()
                .any(|s| !matches!(s.kind, S::Declare { .. } | S::Expr(_) | S::If(..)))
        {
            return None;
        }
        let (ops, states) = lower::loop_body(
            &self.verification,
            lower::Scope::Loop(env, self.file),
            &body.code,
            name,
            first,
            inline,
        )?;
        if states.is_empty() || matches!(&right.kind, E::Id(id) if states.contains_key(id)) {
            return None;
        }

        LoopPlan::assemble(name, count, induction.stride, ops, states, |name, _| {
            env.lookup(name)?.1.as_num()
        })
    }
}

impl LoopPlan {
    fn assemble(
        name: &str,
        count: usize,
        stride: f64,
        ops: Vec<Op>,
        states: HashMap<String, usize>,
        mut read: impl FnMut(&str, Reg) -> Option<f64>,
    ) -> Option<Box<Self>> {
        let mut states = states
            .into_iter()
            .collect::<std::collections::BTreeMap<_, _>>();
        let mut values = [0.; 256];
        let mut code = Vec::with_capacity(ops.len());
        let mut maths = Vec::new();
        let mut writes = Vec::with_capacity(states.len());
        // A result can be a bare input (e.g. a swap). Snapshot those outputs
        // before feeding them back so updates stay parallel across iterations.
        let mut next = ops.len();
        let mut snapshots = vec![];
        for (name, out) in &mut states {
            if *out == 0 || matches!(ops[*out], Op::Read(..)) {
                let temp = Reg::try_from(next).ok()?;
                snapshots.push(Instruction::Copy(temp, *out as Reg));
                *out = next;
                next += 1;
            }
            writes.push((name.clone(), *out as Reg));
        }
        let mut feedback = vec![];
        for (i, op) in ops.into_iter().enumerate() {
            let dst = i as Reg;
            match op {
                Op::Num(n) => values[i] = n,
                Op::Read(_, name, indices) if indices.is_empty() => {
                    values[i] = read(&name, dst)?;
                    if let Some(&out) = states.get(&name) {
                        feedback.push(Instruction::Copy(dst, out as Reg));
                    }
                }
                Op::Math(name, args) => {
                    code.push(Instruction::Math(dst, maths.len() as Reg));
                    maths.push((name, args));
                }
                other => code.push(Instruction::arithmetic(dst, &other)?),
            }
        }
        code.extend(snapshots);
        code.extend(feedback);
        Some(Box::new(Self {
            counter: name.into(),
            count,
            stride,
            values,
            code: code.into(),
            maths: maths.into(),
            writes,
        }))
    }
}

impl LoopPlan {
    #[inline]
    fn step(&mut self) {
        let r = &mut self.values;
        for op in self.code.iter() {
            match *op {
                Instruction::Add(d, x, y) => r[d as usize] = r[x as usize] + r[y as usize],
                Instruction::Sub(d, x, y) => r[d as usize] = r[x as usize] - r[y as usize],
                Instruction::Mul(d, x, y) => r[d as usize] = r[x as usize] * r[y as usize],
                Instruction::Div(d, x, y) => r[d as usize] = r[x as usize] / r[y as usize],
                Instruction::Rem(d, x, y) => r[d as usize] = r[x as usize] % r[y as usize],
                Instruction::Neg(d, x) => r[d as usize] = -r[x as usize],
                Instruction::Binary(op, d, x, y) => {
                    r[d as usize] = super::binary(op, r[x as usize], r[y as usize]);
                }
                Instruction::Select(d, test, yes, no) => {
                    r[d as usize] =
                        super::select(r[test as usize], r[yes as usize], r[no as usize]);
                }
                Instruction::Math(d, index) => {
                    let (name, args) = &self.maths[index as usize];
                    r[d as usize] = super::call_math(name, args, r);
                }
                Instruction::Copy(d, x) => r[d as usize] = r[x as usize],
            }
        }
        r[0] += self.stride;
    }

    fn commit(&self, env: &Env, at: usize) -> Result<()> {
        for (name, slot) in &self.writes {
            env.set(name, Value::Num(self.values[*slot as usize]), at, false)?;
        }
        env.set(&self.counter, Value::Num(self.values[0]), at, false)
    }

    pub(in crate::runtime) fn finish(
        &mut self,
        vm: &mut Execution,
        env: &Env,
        stmt: &Stmt,
        visual: bool,
        before: (usize, usize),
    ) -> Result<()> {
        let at = stmt.at;
        let steps = vm.budget.steps - before.0;
        let bytes = vm.budget.allocated - before.1;
        let rest = self.count - 1;
        if steps > vm.budget.limits.steps.saturating_sub(vm.budget.steps) / rest
            || bytes
                > vm.budget
                    .limits
                    .allocation
                    .saturating_sub(vm.budget.allocated)
                    / rest
        {
            return Ok(());
        }
        // Only the induction binding changes in these non-emitting loops.
        // Keep the measured iteration as a template for inspection on demand.
        let replay = vm.target == Target::Scene && vm.binding.bound();
        let trace = visual && (!replay || crate::cache::enabled(vm));
        let batch = (1024 / steps.max(1)).clamp(1, 64);
        self.step();
        let first = self.values[0];
        let mut body = jit::Body::bind(self, true);
        let native = body.native();
        for i in (0..rest).step_by(batch) {
            let n = batch.min(rest - i);
            if let Err(error) = vm.budget.charge(at, steps * n, bytes * n) {
                body.plan().commit(env, at)?;
                return Err(error);
            }
            body.run(n);
        }
        // These logical scope allocations have been charged in full but
        // only the last scalar outputs survive into the bound scene.
        vm.budget.loop_scratch_charged += rest * bytes;
        if trace {
            vm.defer_frames(&self.counter, rest, first, self.stride);
        }
        if native {
            vm.binding.stats.add("native_loop_iterations", rest as u64);
        }
        self.commit(env, at)?;
        vm.binding.stats.add("numeric_loop_iterations", rest as u64);
        Ok(())
    }
}
