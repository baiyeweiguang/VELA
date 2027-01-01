//! Pure Number operations shared by scalar registers, packed evaluation
//! and the native map emitter. The same SSA slots address all three.
use super::loops::{Map, MapSite};
use std::sync::Arc;
mod tape;
#[cfg(any(test, feature = "scene"))]
pub(in crate::runtime) use tape::Builder;
use tape::Inst;
pub(in crate::runtime) use tape::{Tape, F64};

fn math_fn<'de, D: serde::Deserializer<'de>>(d: D) -> Result<super::MathFn, D::Error> {
    use serde::Deserialize;
    super::MathFn::resolve(&String::deserialize(d)?)
        .ok_or_else(|| serde::de::Error::custom("unknown numeric function"))
}

// A packed invocation fills one scene page. Machine code loops over fixed
// four- or eight-lane stripes, so the executable size is independent of page height.
pub(in crate::runtime) const LANES: usize = crate::runtime::BATCH_ROWS;
const _: () = assert!(LANES.is_multiple_of(8) && LANES <= 64);
pub(in crate::runtime) const REGISTERS: usize = 96;
pub(in crate::runtime) type Column = [f64; LANES];
pub(in crate::runtime) type Frame = [Column; REGISTERS];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub(in crate::runtime) enum Kernel {
    Neg,
    Not,
    Binary(crate::ir::Op),
    Select,
    Math(#[serde(deserialize_with = "math_fn")] super::MathFn),
}
// Both the interpreter and its hot-path plan use VELA's Number operations.
// In particular, min, max and round preserve JavaScript's signed zeros.
pub(in crate::runtime) fn math(k: Kernel, x: f64, y: f64) -> f64 {
    use crate::builtins::arithmetic;
    use Kernel::*;
    match k {
        Binary(op) => arithmetic(op, x, y),
        Neg => -x,
        Math(f) => f.call(&[x, y]),
        _ => unreachable!("validated numeric math instruction"),
    }
}

/// Arguments are column slots. The second destination of paired trig is
/// written in the same pass, without changing either result's binary64 bits.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(in crate::runtime) struct Operation {
    pub target: u8,
    pub op: Kernel,
    pub x: u8,
    pub y: u8,
    pub pair: Option<u8>,
    // Part of the native cache key. Never key a broadcast on its value.
    pub uniform: [bool; 2],
    pub temporary: bool,
}
// A packed loop cursor often spans consecutive integers. Prove that
// shape and the broadcast divisor from this batch alone, including the
// sign of zero and any clamped tail. At most one wrap can occur.
fn consecutive(values: &mut Frame, op: Operation) -> bool {
    let x = &values[op.x as usize];
    let y = &values[op.y as usize];
    let (start, period) = (x[0], y[0]);
    if start.to_bits() <= ((u32::MAX - LANES as u32) as f64).to_bits()
        && start == start.trunc()
        && (LANES as f64..=u32::MAX as f64).contains(&period)
        && period == period.trunc()
        && (op.uniform[1] || y.iter().all(|&v| v == period))
    {
        let base = (start as u32 % period as u32) as f64;
        if (0..LANES).fold(true, |ok, i| ok & (x[i] == start + i as f64)) {
            let out = &mut values[op.target as usize];
            if base + LANES as f64 <= period {
                for (i, dst) in out.iter_mut().enumerate() {
                    *dst = base + i as f64;
                }
            } else {
                for (i, dst) in out.iter_mut().enumerate() {
                    let r = base + i as f64;
                    *dst = if r >= period { r - period } else { r };
                }
            }
            return true;
        }
    }
    false
}

impl Operation {
    pub fn vector(self) -> bool {
        use crate::ir::Op::{Add, Div, Mul, Sub};
        matches!(
            self.op,
            Kernel::Binary(Add | Div | Mul | Sub) | Kernel::Math(super::MathFn::Sqrt)
        )
    }

    #[inline]
    pub fn execute(self, values: &mut Frame) {
        use super::MathFn::*;
        use crate::ir::Op::{Add, Div, Mul, Rem, Sub};
        use Kernel::*;
        if self.op == Binary(Rem) && consecutive(values, self) {
            return;
        }
        // SSA pairs have distinct destinations. Keep the value-returning
        // path below for single results and raw maps with aliased slots.
        #[cfg(target_arch = "aarch64")]
        if let (Math(Sin | Cos), Some(second)) = (self.op, self.pair) {
            if let Ok([x, a, b]) =
                values.get_disjoint_mut([self.x as usize, self.target as usize, second as usize])
            {
                let (sin, cos) = if self.op == Math(Sin) { (a, b) } else { (b, a) };
                return crate::math::sincos_into(x, sin, cos);
            }
        }
        let x = &values[self.x as usize];
        let y = &values[self.y as usize];
        values[self.target as usize] = match self.op {
            Binary(Add) => std::array::from_fn(|i| x[i] + y[i]),
            Binary(Sub) => std::array::from_fn(|i| x[i] - y[i]),
            Binary(Mul) => std::array::from_fn(|i| x[i] * y[i]),
            Binary(Div) => std::array::from_fn(|i| x[i] / y[i]),
            Binary(Rem) => std::array::from_fn(|i| x[i] % y[i]),
            Neg => x.map(|v| -v),
            Math(Abs) => x.map(f64::abs),
            Math(Sqrt) => x.map(f64::sqrt),
            Math(Sin | Cos) => {
                #[cfg(target_arch = "aarch64")]
                let (sin, cos) = crate::math::sincos_columns(x);
                #[cfg(not(target_arch = "aarch64"))]
                let (sin, cos) = {
                    let both = x.map(crate::math::sincos);
                    (both.map(|p| p.0), both.map(|p| p.1))
                };
                let (first, second) = if self.op == Math(Sin) {
                    (sin, cos)
                } else {
                    (cos, sin)
                };
                if let Some(dest) = self.pair {
                    values[dest as usize] = second;
                }
                first
            }
            _ => std::array::from_fn(|i| math(self.op, x[i], y[i])),
        };
    }
}

/// Schedule independent rows once. Constants and uniform inputs need only a
/// single scalar evaluation per invocation. Native code and the column
/// interpreter consume exactly the same operations, including paired trig.
pub(in crate::runtime) struct Batch {
    tape: Tape,
    fixed: Box<[u8]>,
    inputs: Box<[(u8, u8)]>,
    ops: Arc<[Operation]>,
    site: MapSite,
}

#[derive(Default)]
pub(in crate::runtime) struct Scratch {
    values: Option<Box<Frame>>,
    native: Option<Map>,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(in crate::runtime) enum Tier {
    Packed,
    Native,
    Fallback,
}

impl Batch {
    pub fn new(tape: Tape, varying: impl Fn(u8) -> bool) -> Self {
        let mut dynamic = [false; REGISTERS];
        let mut fixed = Vec::new();
        let mut inputs = Vec::new();
        let mut ops = Vec::<Operation>::new();
        let mut trig = [None::<usize>; REGISTERS];
        for (i, &inst) in tape.code().iter().enumerate() {
            let target = i as u8;
            dynamic[i] = match inst {
                Inst::Input(slot) => varying(slot),
                Inst::Constant(_) => false,
                Inst::Apply(_, F64(x), F64(y)) => dynamic[x as usize] || dynamic[y as usize],
            };
            if !dynamic[i] {
                fixed.push(target);
                continue;
            }
            match inst {
                Inst::Input(slot) => inputs.push((target, slot)),
                Inst::Apply(op, F64(x), F64(y)) => {
                    use super::MathFn::{Cos, Sin};
                    if matches!(op, Kernel::Math(Sin | Cos)) {
                        let prior = &mut trig[x as usize];
                        if let Some(j) = *prior {
                            if ops[j].op != op {
                                ops[j].pair = Some(target);
                                *prior = None;
                                continue;
                            }
                        }
                        *prior = Some(ops.len());
                    }
                    ops.push(Operation {
                        target,
                        op,
                        x,
                        y,
                        pair: None,
                        uniform: [!dynamic[x as usize], !dynamic[y as usize]],
                        temporary: false,
                    });
                }
                Inst::Constant(_) => unreachable!("constant cannot vary"),
            }
        }
        Self {
            tape,
            fixed: fixed.into(),
            inputs: inputs.into(),
            ops: ops.into(),
            site: MapSite::default(),
        }
    }

    /// Only declared outputs and finite_prefix will be observed. Default
    /// batches remain fully inspectable, including all intermediate columns.
    pub fn outputs_only(mut self) -> Self {
        use crate::ir::Op::Div;
        let mut keep = [false; REGISTERS];
        for &F64(slot) in self.outputs() {
            keep[slot as usize] = true;
        }
        let mut local = [false; REGISTERS];
        let mut propagates = [false; REGISTERS];
        let ops = Arc::make_mut(&mut self.ops);
        for op in ops.iter() {
            // SSA slots never change definition. A helper ends the stripe,
            // so every value read beyond it needs a backing column.
            if !op.vector() {
                local.fill(false);
            }
            for (index, slot) in [op.x, op.y].into_iter().enumerate() {
                let i = slot as usize;
                if !local[i] {
                    keep[i] = true;
                } else if index == 0 || op.op != Kernel::Binary(Div) {
                    // A non-finite operand forces a non-finite result in
                    // this lane, except for the divisor (1 / inf is finite).
                    // At least one such edge suffices, transitively.
                    propagates[i] = true;
                }
            }
            local[op.target as usize] = op.vector();
        }
        for op in ops {
            let d = op.target as usize;
            op.temporary = !keep[d] && propagates[d];
        }
        self
    }

    pub fn outputs(&self) -> &[F64] {
        self.tape.outputs()
    }
    pub fn work(&self, first: bool) -> usize {
        self.tape.code().len() - if first { 0 } else { self.fixed.len() }
    }
    pub fn prepare(
        &self,
        scratch: &mut Scratch,
        mut input: impl FnMut(u8) -> Option<f64>,
        finite: bool,
    ) -> Option<()> {
        if scratch
            .native
            .as_ref()
            .is_some_and(|m| !m.matches(&self.ops))
        {
            scratch.native = None;
        }
        let values = scratch
            .values
            .get_or_insert_with(|| Box::new([[0.; LANES]; REGISTERS]));
        for &id in &self.fixed {
            let x = self
                .tape
                .value(self.tape.code()[id as usize], &mut input, |r| {
                    values[r.0 as usize][0]
                })?;
            if finite && !x.is_finite() {
                return None;
            }
            values[id as usize] = [x; LANES];
        }
        Some(())
    }
    // Keep dispatch and input filling in the consumer loop. The larger
    // column helpers should not add a call to every native page.
    #[inline(always)]
    pub fn run(&self, scratch: &mut Scratch, mut input: impl FnMut(u8) -> Column) -> Tier {
        let values = scratch.values.as_mut().expect("prepared numeric columns");
        for &(id, slot) in &self.inputs {
            values[id as usize] = input(slot);
        }
        if scratch.native.is_none() {
            scratch.native = self.site.select(&self.ops);
        }
        if let Some(map) = &scratch.native {
            if map.run(values) {
                return Tier::Native;
            }
        }
        for op in self.ops.iter() {
            op.execute(values);
        }
        if scratch.native.is_some() {
            Tier::Fallback
        } else {
            Tier::Packed
        }
    }

    // Scene expressions reject non-finite intermediates, even if masked by
    // a later operation. Replay from the first bad row for precise diagnostics.
    // Both results of a paired sin/cos have the same finiteness.
    pub fn finite_prefix(&self, scratch: &Scratch) -> usize {
        let mut end = LANES;
        for op in self.ops.iter() {
            if op.temporary {
                continue;
            }
            let column = scratch.column(F64(op.target));
            if !column.iter().fold(true, |ok, x| ok & x.is_finite()) {
                end = end.min(column.iter().position(|x| !x.is_finite()).unwrap());
            }
        }
        end
    }
}
impl Scratch {
    pub fn column(&self, reg: F64) -> &Column {
        &self.values.as_ref().expect("prepared numeric columns")[reg.0 as usize]
    }
}
