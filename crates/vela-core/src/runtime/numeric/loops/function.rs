//! Request-local function registers use the loop emitter and its shared,
//! immutable code. Captured arrays and effects keep their per-call checks.
use super::*;

#[derive(Default)]
pub(in crate::runtime::numeric) enum Dispatch {
    Warming(usize),
    Ready(jit::Function, u16),
    #[default]
    Interpreted,
}

impl Dispatch {
    // Decide once, after freezing event captures and before compacting ops.
    pub(in crate::runtime::numeric) fn new(ops: &[Op]) -> Self {
        if ops.len() >= 4
            && ops.iter().all(|op| {
                matches!(op, Op::Num(_) | Op::Arg(_)) || Instruction::arithmetic(0, op).is_some()
            })
        {
            Self::Warming(8192 / ops.len() + 1)
        } else {
            Self::Interpreted
        }
    }
    pub(in crate::runtime::numeric) fn evaluate(
        &mut self,
        ops: &[Op],
        args: &[Value],
        values: &mut Vec<f64>,
    ) -> Option<bool> {
        // Calls with indices or captured cells must perform ordered reads.
        // Only prepare pure functions once they have repaid dispatch costs.
        match self {
            Self::Warming(work) if *work > 1 => {
                *work -= 1;
                return Some(false);
            }
            Self::Warming(_) => {
                *self = Self::compile(ops, values).unwrap_or(Self::Interpreted);
            }
            Self::Interpreted => return Some(false),
            Self::Ready(..) => {}
        }
        let Self::Ready(kernel, mask) = self else {
            return Some(false);
        };
        let regs: &mut [f64; 256] = values
            .as_mut_slice()
            .try_into()
            .expect("allocated function frame");
        for (i, v) in args.iter().enumerate() {
            if *mask & (1 << i) != 0 {
                regs[i] = v.as_num()?;
            }
        }
        kernel.run(regs);
        Some(true)
    }
    fn compile(ops: &[Op], values: &mut Vec<f64>) -> Option<Self> {
        let mut tape = Vec::with_capacity(ops.len());
        let mut mask = 0u16;
        for (i, op) in ops.iter().enumerate() {
            match op {
                Op::Num(_) => {}
                Op::Arg(id) if i == *id && i < 16 => mask |= 1 << i,
                _ => tape.push(Instruction::arithmetic(i as Reg, op)?),
            }
        }
        let kernel = jit::Function::compile(&tape)?;
        values.resize(256, 0.);
        for (i, op) in ops.iter().enumerate() {
            if let Op::Num(value) = op {
                values[i] = *value;
            }
        }
        Some(Self::Ready(kernel, mask))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hot_function_rebinds_arguments_and_rechecks_types() {
        let ops = [
            Op::Arg(0),
            Op::Num(3.),
            Op::Binary(Operator::Mul, 0, 1),
            Op::Binary(Operator::Add, 2, 0),
        ];
        let mut dispatch = Dispatch::Warming(1);
        let mut values = vec![];
        for input in [-2., 0., 0.125, 1_000_000.] {
            if !dispatch
                .evaluate(&ops, &[Value::Num(input)], &mut values)
                .unwrap()
            {
                // Hosts with executable memory disabled use the evaluator.
                assert!(matches!(dispatch, Dispatch::Interpreted));
                return;
            }
            assert_eq!(values[3], input * 4.);
            assert!(dispatch
                .evaluate(&ops, &[Value::Null], &mut values)
                .is_none());
        }
    }
}
