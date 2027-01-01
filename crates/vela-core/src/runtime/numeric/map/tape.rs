//! A straight-line SSA slice. Every defined register, input and output is
//! binary64. Predicates, effects and lazy branches stay with their caller.
//! Destinations are implicit. Keep literal bits out of the instruction stream
//! so a negative zero survives even a JSON round trip.
use super::{math, Kernel, REGISTERS};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::runtime) struct F64(pub u8);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::runtime::numeric) enum Inst {
    Input(u8),
    Constant(u8),
    Apply(Kernel, F64, F64),
}

impl Kernel {
    // Variadic functions are admitted only in their two-argument form.
    pub(in crate::runtime::numeric) fn operands(self) -> Option<usize> {
        use crate::ir::Op::*;
        match self {
            Self::Neg => Some(1),
            Self::Math(f) => Some(f.arity().unwrap_or(2)),
            Self::Binary(
                Add | Sub | Mul | Div | Rem | Pow | BitAnd | BitOr | BitXor | Shl | Shr | Ushr,
            ) => Some(2),
            _ => None,
        }
    }
}

#[derive(Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(in crate::runtime) struct Builder {
    inputs: u8,
    code: Vec<Inst>,
    bits: Vec<u64>,
    outputs: Vec<F64>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(try_from = "Builder")]
pub(in crate::runtime) struct Tape(Builder);

impl TryFrom<Builder> for Tape {
    type Error = &'static str;
    fn try_from(raw: Builder) -> Result<Self, Self::Error> {
        let n = raw.code.len();
        if n > REGISTERS
            || raw.bits.len() > n
            || raw.inputs > 128
            || !(1..=16).contains(&raw.outputs.len())
            || raw.outputs.iter().any(|r| r.0 as usize >= n)
        {
            return Err("invalid numeric register layout");
        }
        for (i, op) in raw.code.iter().enumerate() {
            let valid = match *op {
                Inst::Input(slot) => slot < raw.inputs,
                Inst::Constant(k) => (k as usize) < raw.bits.len(),
                Inst::Apply(k, x, y) => {
                    (x.0 as usize) < i
                        && (y.0 as usize) < i
                        && k.operands().is_some_and(|arity| arity == 2 || x == y)
                }
            };
            if !valid {
                return Err("invalid numeric instruction or operand");
            }
        }
        Ok(Self(raw))
    }
}

impl Builder {
    fn emit(&mut self, op: Inst) -> Option<F64> {
        let i = self.code.len();
        if i >= REGISTERS {
            return None;
        }
        self.code.push(op);
        Some(F64(i as u8))
    }
    pub fn constant(&mut self, x: f64) -> Option<F64> {
        let i = self.bits.len();
        self.bits.push(x.to_bits());
        self.emit(Inst::Constant(i as u8))
    }
    pub fn input(&mut self, slot: u8) -> Option<F64> {
        self.emit(Inst::Input(slot))
    }
    pub fn apply(&mut self, k: Kernel, args: &[F64]) -> Option<F64> {
        if args.len() != k.operands()? {
            return None;
        }
        self.emit(Inst::Apply(k, args[0], *args.last()?))
    }
    pub fn finish(mut self, inputs: u8, outputs: Vec<F64>) -> Option<Tape> {
        self.inputs = inputs;
        self.outputs = outputs;
        Tape::try_from(self).ok()
    }
}

impl Tape {
    pub fn outputs(&self) -> &[F64] {
        &self.0.outputs
    }
    pub fn instructions(&self) -> usize {
        self.0
            .code
            .iter()
            .filter(|op| matches!(op, Inst::Apply(..)))
            .count()
    }
    pub(in crate::runtime::numeric) fn code(&self) -> &[Inst] {
        &self.0.code
    }
    pub(super) fn value(
        &self,
        op: Inst,
        mut input: impl FnMut(u8) -> Option<f64>,
        get: impl Fn(F64) -> f64,
    ) -> Option<f64> {
        Some(match op {
            Inst::Constant(i) => f64::from_bits(self.0.bits[i as usize]),
            Inst::Input(i) => input(i)?,
            Inst::Apply(k, x, y) => math(k, get(x), get(y)),
        })
    }
    pub fn evaluate(
        &self,
        mut input: impl FnMut(u8) -> Option<f64>,
        values: &mut Vec<f64>,
    ) -> Option<()> {
        values.clear();
        for &op in self.code() {
            let v = self.value(op, &mut input, |r| values[r.0 as usize])?;
            values.push(v);
        }
        Some(())
    }
}

impl Tape {
    /// Captures must have already been proven immutable or frozen at the
    /// event boundary. Keep all register numbers (including unused inputs)
    /// intact for logical cost accounting and the caller's output slots.
    pub(in crate::runtime::numeric) fn lower(
        ops: &[super::super::Op],
        inputs: usize,
        outputs: &[usize],
    ) -> Option<Self> {
        use super::super::Op;
        if ops.len() > REGISTERS {
            return None;
        }
        let mut b = Builder::default();
        let reg = |r: usize| F64(r as u8);
        for op in ops {
            match *op {
                Op::Arg(i) => b.input(i as u8)?,
                Op::Num(x) => b.constant(x)?,
                Op::Neg(x) => b.apply(Kernel::Neg, &[reg(x)])?,
                Op::Binary(k, x, y) => b.apply(Kernel::Binary(k), &[reg(x), reg(y)])?,
                Op::Math(f, ref args) => match args[..] {
                    [x] => b.apply(Kernel::Math(f), &[reg(x)])?,
                    [x, y] => b.apply(Kernel::Math(f), &[reg(x), reg(y)])?,
                    _ => return None,
                },
                _ => return None,
            };
        }
        b.finish(inputs as u8, outputs.iter().copied().map(reg).collect())
    }
}
