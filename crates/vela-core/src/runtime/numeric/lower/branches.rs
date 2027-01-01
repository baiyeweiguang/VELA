//! Select only between total numeric expressions. Evaluation of either arm
//! cannot call user code, access an indexed element or publish a side effect.
use super::*;

impl Builder<'_> {
    // Every allowed expression in an arm costs one eval step per node and
    // no allocation. A different cost could invalidate the first iteration's
    // resource measurement when the branch changes. Leave it to the VM.
    pub(super) fn branches(
        &mut self,
        test: &Expr,
        yes: &Expr,
        no: &Expr,
        vars: &Vars,
        f: Scope<'_>,
        depth: usize,
    ) -> Option<(Slot, Slot, Slot)> {
        use Operator::*;
        let mut test = test;
        while let E::Group(inner) = &test.kind {
            self.fuel = self.fuel.checked_sub(1)?;
            test = inner;
        }
        let predicate = match &test.kind {
            E::Binary(op @ (Lt | Le | Gt | Ge | Eq | Ne), x, y) => {
                self.fuel = self.fuel.checked_sub(1)?;
                let a = self.expr(x, vars, f, depth)?;
                let b = self.expr(y, vars, f, depth)?;
                self.emit(Op::Binary(*op, a, b))?
            }
            _ => self.expr(test, vars, f, depth)?,
        };
        self.speculative = true;
        let start = self.fuel;
        let a = self.expr(yes, vars, f, depth)?;
        let middle = self.fuel;
        let b = self.expr(no, vars, f, depth)?;
        self.speculative = false;
        (start - middle == middle - self.fuel).then_some((predicate, a, b))
    }

    // Matching single assignments have identical block, statement and
    // reference costs. Merge the two candidate values before the one write.
    pub(super) fn branch_assignment(
        &mut self,
        test: &Expr,
        yes: &crate::ir::Block,
        no: &crate::ir::Block,
        vars: &mut Vars,
        f: Scope<'_>,
        depth: usize,
    ) -> Option<()> {
        fn assignment(block: &crate::ir::Block) -> Option<(&str, Operator, &Expr)> {
            let [stmt] = block.code.as_slice() else {
                return None;
            };
            let S::Expr(e) = &stmt.kind else { return None };
            let E::Assign(op, target, rhs) = &e.kind else {
                return None;
            };
            Some((target.ident()?, *op, rhs))
        }
        let (name, a, yes) = assignment(yes)?;
        let (other, b, no) = assignment(no)?;
        if name != other {
            return None;
        }
        let (cond, yes, no) = self.branches(test, yes, no, vars, f, depth)?;
        self.assign(name, vars, f, depth, |builder, left| {
            let yes = builder.assigned(a, left, yes)?;
            let no = builder.assigned(b, left, no)?;
            builder.emit(Op::Select(cond, yes, no))
        })
    }
}
