//! Immutable loop body in a scene's typed dependency graph. Lower once, bind
//! numeric slots per invocation. No Env, AST or VM pointer survives lowering.
use super::*;
use crate::scene::{CancelToken, Error, Result};
use sha2::{Digest, Sha256};

#[derive(Debug)]
pub(in crate::runtime) struct Fold {
    site: jit::Site,
    code: Arc<[Instruction]>,
    maths: Arc<[(MathFn, Vec<usize>)]>,
    initial: Box<[f64; 256]>,
    inputs: Box<[Reg]>,
    outputs: Box<[Reg]>,
    inclusive: bool,
    pub(in crate::runtime) scan: bool,
}

impl Fold {
    pub(in crate::runtime) fn lower(
        symbols: &dyn lower::Lexical,
        body: &[Stmt],
        name: &str,
        inclusive: bool,
        mut input: impl FnMut(&str) -> Option<()>,
        mut output: impl FnMut(&str) -> Option<()>,
    ) -> Option<Self> {
        let (ops, states) = lower::loop_body(
            &Default::default(),
            lower::Scope::Program(symbols),
            body,
            name,
            0.,
            true,
        )?;
        if states.is_empty() {
            return None;
        }
        let mut slots = vec![];
        let plan = LoopPlan::assemble(name, 0, 1., ops, states, |capture, index| {
            input(capture)?;
            slots.push(index);
            Some(0.)
        })?;
        let mut outputs = vec![];
        for (target, slot) in &plan.writes {
            output(target)?;
            outputs.push(*slot);
        }
        Some(Self {
            site: Default::default(),
            code: plan.code,
            maths: plan.maths,
            initial: Box::new(plan.values),
            inputs: slots.into(),
            outputs: outputs.into(),
            inclusive,
            scan: false,
        })
    }

    // Content fingerprint for the draw cache. Include the complete data
    // flow, literal bits (including -0) and output order, never source spans.
    pub(in crate::runtime) fn digest(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"vela/fold/1");
        h.update([self.inclusive as u8, self.scan as u8]);
        serde_json::to_writer(
            &mut h,
            &(&self.code, &self.maths, &self.inputs, &self.outputs),
        )
        .expect("scalar loop metadata");
        for n in self.initial.iter() {
            h.update(n.to_bits().to_le_bytes());
        }
        h.finalize().into()
    }
    pub(in crate::runtime) fn run(
        &self,
        mut args: impl ExactSizeIterator<Item = f64>,
        at: usize,
        cancel: &CancelToken,
        budget: u64,
        prefix: &mut Vec<Vec<f64>>,
        mut emit: impl FnMut(usize, f64),
    ) -> Result<(u64, u64, bool)> {
        debug_assert_eq!(args.len(), self.inputs.len() + 2);
        let (first, end) = (args.next().unwrap(), args.next().unwrap());
        let count = end - first + f64::from(self.inclusive);
        let valid = |v: f64| v.fract() == 0. && v.abs() < (1u64 << 52) as f64;
        let work = (count as u64).saturating_mul(self.code.len() as u64 + 1);
        // Nonintegral or empty loops must retain ordinary JS semantics. A
        // large request must also pass the VM's normal resource accounting.
        if !valid(first) || !valid(end) || !(1.0..=1_000_000.).contains(&count) || work > budget {
            return Err(Error::new(
                "E_NUMERIC",
                "Loop requires ordinary evaluation",
                at,
            ));
        }
        let mut plan = LoopPlan {
            counter: String::new(),
            count: count as usize,
            stride: 1.,
            values: *self.initial,
            code: self.code.clone(),
            maths: self.maths.clone(),
            writes: vec![],
        };
        plan.values[0] = first;
        for (&slot, value) in self.inputs.iter().zip(args) {
            plan.values[slot as usize] = value;
        }
        cancel.check()?;
        plan.step();
        let rest = plan.count - 1;
        let mut body = jit::Body::at(&mut plan, true, Some(&self.site));
        let native = body.native();
        let batch = (1024 / (self.code.len() + 1)).clamp(1, 64);
        if self.scan {
            // Preserve scalar update order. Each output is a contiguous
            // prefix column; the same guarded native body serves both modes.
            if (rest + 1).saturating_mul(self.outputs.len()) > 1_000_000 {
                return Err(Error::new(
                    "E_NUMERIC",
                    "Scan exceeds register storage budget",
                    at,
                ));
            }
            prefix.extend(self.outputs.iter().map(|_| Vec::with_capacity(rest + 1)));
            for i in 0..=rest {
                if i % batch == 0 {
                    cancel.check()?;
                }
                if i != 0 {
                    body.run(1);
                }
                for (&slot, out) in self.outputs.iter().zip(prefix.iter_mut()) {
                    out.push(body.plan().values[slot as usize]);
                }
            }
        } else {
            for i in (0..rest).step_by(batch) {
                cancel.check()?;
                body.run(batch.min(rest - i));
            }
        }
        for (i, &slot) in self.outputs.iter().enumerate() {
            emit(i, plan.values[slot as usize]);
        }
        Ok((work, rest as u64, native))
    }
}
