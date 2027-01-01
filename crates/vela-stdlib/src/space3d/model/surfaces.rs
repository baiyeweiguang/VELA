use super::{optional, read_points, Context, Model};
use crate::geometry::{
    close_ring,
    surfaces::{self, grid},
};
use crate::Result;
use crate::{binding::Host, value::Value};
pub(super) fn loft<H: Host>(ctx: &mut Context<'_, H>, args: &[Value<H::T>]) -> Result<Value<H::T>> {
    ctx.arity(args, "loft", 1, 1)?;
    let invalid = || ctx.invalid("loft requires at least two cross-section rings");
    let rings = args[0]
        .as_array()
        .filter(|r| r.len() >= 2)
        .ok_or_else(invalid)?;
    let rows = rings.len();
    let cols = rings[0].as_array().ok_or_else(invalid)?.len();
    ctx.charge(rows, 0)?;
    for ring in rings.iter() {
        if cols < 3 || !ring.as_array().is_some_and(|r| r.len() == cols) {
            return Err(ctx.invalid(
                "All loft rings must have the same vertex count and at least three vertices each",
            ));
        }
    }
    ctx.reserve(cols * rows, cols * (rows - 1))?;
    let mut points = Vec::with_capacity(cols * rows);
    for ring in rings.iter() {
        for p in ring.as_array().expect("validated ring").iter() {
            points.push(ctx.point(p)?);
        }
    }
    grid(ctx, &points, cols, rows, true, false, true)
}

pub(super) fn surface<H: Host>(
    ctx: &mut Context<'_, H>,
    args: &[Value<H::T>],
) -> Result<Value<H::T>> {
    ctx.arity(args, "surface", 3, 4)?;
    let callback = &args[0];
    if !callback.callable() {
        return Err(ctx.invalid("Expected a compile-time function as the callback"));
    }
    let (mut u, mut v) = (false, false);
    if let Some(options) = optional(args, 3) {
        let invalid =
            || ctx.invalid("surface accepts only the boolean options closedU and closedV");
        let Value::Object(options) = options else {
            return Err(invalid());
        };
        let options = options.borrow();
        for (key, value) in options.iter() {
            match (key.as_str(), value) {
                ("closedU", Value::Bool(flag)) => u = *flag,
                ("closedV", Value::Bool(flag)) => v = *flag,
                _ => return Err(invalid()),
            }
        }
    }
    let nu = ctx.segments(&args[1], if u { 3 } else { 1 })?;
    let nv = ctx.segments(&args[2], if v { 3 } else { 1 })?;
    let cols = nu + usize::from(!u);
    let rows = nv + usize::from(!v);
    ctx.reserve(cols * rows, nu * nv)?;
    let mut points = Vec::with_capacity(cols * rows);
    for j in 0..rows {
        for i in 0..cols {
            let uv = vec![
                Value::Num(i as f64 / nu as f64),
                Value::Num(j as f64 / nv as f64),
            ];
            let point = ctx.vm.call(callback.clone(), uv, ctx.at)?;
            // The callback may reuse a mutable array on the next invocation.
            points.push(ctx.point(&point)?);
        }
    }
    grid(ctx, &points, cols, rows, u, v, false)
}
pub(super) fn sweep<H: Host>(
    ctx: &mut Context<'_, H>,
    args: &[Value<H::T>],
) -> Result<Value<H::T>> {
    ctx.arity(args, "sweep", 2, 3)?;
    let raw_path = &args[1];
    let mut path = if let Value::Curve(curve) = raw_path {
        curve.spaced(ctx, 64)?
    } else {
        read_points::<3, _>(ctx, raw_path, 0)?
    };
    let closed = close_ring(ctx, &mut path)?;
    let raw = &args[0];
    let circular = !matches!(raw, Value::Array(_));
    let profile = if !circular {
        if args.len() != 2 {
            return Err(
                ctx.invalid("sweep accepts a segment count only with a circular tube radius")
            );
        }
        let mut profile = read_points::<2, _>(ctx, raw, 0)?;
        close_ring(ctx, &mut profile)?;
        profile
    } else {
        let radius = ctx.positive(raw)?;
        let n = optional(args, 2).map_or(Ok(16), |v| ctx.segments(v, 3))?;
        surfaces::circle(ctx, radius, n)?
    };
    surfaces::sweep(ctx, &path, closed, &profile, circular)
}
