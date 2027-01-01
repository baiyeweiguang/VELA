use super::{optional, read_points, Context};
use crate::geometry::solids::*;
use crate::geometry::Model;
use crate::Result;
use crate::{binding::Host, value::Value};

pub(super) fn solid<H: Host>(
    ctx: &mut Context<'_, H>,
    name: &str,
    args: &[Value<H::T>],
) -> Result<Value<H::T>> {
    let length = |i, default| optional(args, i).map_or(Ok(default), |v| ctx.positive(v));
    let segments =
        |i, default, min| optional(args, i).map_or(Ok(default), |v| ctx.segments(v, min));
    if name == "lathe" {
        ctx.arity(args, name, 1, 2)?;
        let n = segments(1, 32, 3)?;
        let profile = read_points(ctx, &args[0], n)?;
        return lathe(ctx, profile, n);
    }
    if name == "icosahedron" {
        ctx.arity(args, name, 0, 1)?;
        let s = length(0, 2.)? / 2.;
        return icosahedron(ctx, s);
    }
    ctx.arity(args, name, 0, if name == "torus" { 4 } else { 3 })?;
    let r = length(0, 1.)?;
    match name {
        "box" => {
            let x = r / 2.;
            let y = length(1, r)? / 2.;
            let z = length(2, r)? / 2.;
            cuboid(ctx, x, y, z)
        }
        "cone" | "cylinder" => {
            let y = length(1, 1.)? / 2.;
            let n = segments(2, 24, 3)?;
            let top = if name == "cone" { 0. } else { r };
            revolve(ctx, &[[r, -y], [top, y]], n, false, true)
        }
        "sphere" => {
            let n = segments(1, 24, 3)?;
            let m = segments(2, 12, 2)?;
            sphere(ctx, r, n, m)
        }
        "torus" => {
            let tube = length(1, 0.25)?;
            let n = segments(2, 36, 3)?;
            let m = segments(3, 16, 3)?;
            if tube >= r {
                return Err(
                    ctx.invalid("The torus tube radius must be smaller than the major radius")
                );
            }
            ctx.number(&Value::Num(r + tube))?;
            torus(ctx, r, tube, n, m)
        }
        _ => unreachable!(),
    }
}
