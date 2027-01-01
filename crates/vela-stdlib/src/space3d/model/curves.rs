use super::{read_points, Context, Curve, Model};
use crate::Result;
use crate::{
    binding::Host,
    value::{Types, Value},
};
use std::rc::Rc;

pub(super) fn evaluate<H: Host>(
    curve: &Curve,
    ctx: &mut Context<'_, H>,
    name: &str,
    args: &[Value<H::T>],
) -> Result<Value<H::T>> {
    let arity = usize::from(name != "getLength");
    ctx.arity(args, name, arity, arity)?;
    if name == "getLength" {
        ctx.charge(1, 0)?;
        return Ok(Value::Num(curve.length()));
    }
    if name == "getSpacedPoints" {
        let n = ctx.segments(&args[0], 1)?;
        let points = curve.spaced(ctx, n)?;
        return Ok(Value::array(
            points.into_iter().map(Context::<H>::vertex).collect(),
        ));
    }
    let u = ctx.number(&args[0])?;
    if !(0.0..=1.0).contains(&u) {
        return Err(ctx.invalid("Arc length fraction must be in [0,1]"));
    }
    if name != "getFrameAt" {
        ctx.capacity(3, 0)?;
        ctx.charge(128, 192)?;
        let v = if name == "getPointAt" {
            curve.point(ctx, u)?
        } else {
            curve.tangent(ctx, u)?
        };
        return Ok(Context::<H>::vertex(v));
    }
    ctx.charge(176, 768)?;
    let [x, y, t, p] = curve.frame(ctx, u)?;
    // Frames use the same column-major value as other VELA transforms.
    let elements = vec![
        x[0], x[1], x[2], 0., y[0], y[1], y[2], 0., t[0], t[1], t[2], 0., p[0], p[1], p[2], 1.,
    ];
    Ok(Value::Matrix(Rc::new(H::T::matrix(elements, ctx.at)?)))
}

pub(super) fn curve<H: Host>(
    ctx: &mut Context<'_, H>,
    name: &str,
    args: &[Value<H::T>],
) -> Result<Value<H::T>> {
    let bezier = name == "bezier";
    ctx.arity(args, name, 1, if bezier { 1 } else { 2 })?;
    let closed = match args.get(1) {
        None | Some(Value::Undefined) => false,
        Some(Value::Bool(v)) => *v,
        _ => return Err(ctx.invalid("The closed argument of catmullRom must be a boolean")),
    };
    let n = args[0]
        .as_array()
        .ok_or_else(|| ctx.invalid("Expected an array of 3D control points"))?
        .len();
    if bezier && n != 3 && n != 4 {
        return Err(ctx.invalid("bezier requires 3 or 4 control points"));
    }
    if !bezier && n < 2 {
        return Err(ctx.invalid("catmullRom requires at least two control points"));
    }
    let points = read_points::<3, _>(ctx, &args[0], 0)?;
    let curve = Curve::build(ctx, bezier, closed, points)?;
    Ok(Value::Curve(Rc::new(curve)))
}
