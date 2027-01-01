//! Work duration and exact decimal boundaries shared by all output formats.
use crate::{
    ir::{self, Stmt},
    Env, Error, Execution, Result, Value,
};

pub(crate) use vela_stdlib::clock::{parse_time, seconds};
pub(crate) fn checked_duration(v: &Value, at: usize) -> Result<f64> {
    parse_time(v)
        .filter(|t| t.is_finite() && *t > 0.)
        .ok_or_else(|| {
            Error::new(
                at,
                "E_DURATION",
                "Expected a positive finite work duration in seconds, s or ms",
            )
        })
}

impl Execution {
    /// A draw kernel can bypass file execution when the clock is a literal
    /// or a direct input. Resolve it in the same parameter environment.
    pub(crate) fn numeric_duration(&mut self, program: &ir::Program) -> Result<()> {
        let Some(expr) = program.block.code.iter().find_map(Stmt::work_duration) else {
            return Ok(());
        };
        let env = Env::new(None);
        if let ir::ExprKind::Id(name) = &expr.kind {
            env.define(name, Value::Num(self.verification.inputs[name]), false);
        }
        self.work_duration(expr, &env)
    }

    pub(crate) fn work_duration(&mut self, expr: &ir::Expr, env: &Env) -> Result<()> {
        let value = self.eval(expr, env)?;
        self.duration = Some(checked_duration(&value, expr.at)?);
        Ok(())
    }
}
