use super::{Context, RANGE};
use crate::geometry::{Contours, Model};
use crate::Result;
use crate::{binding::Host, value::Value};

fn read<H: Host>(
    contours: &mut Contours,
    ctx: &mut Context<'_, H>,
    profile: &Value<H::T>,
) -> Result<()> {
    if let Some(list) = profile.as_array().filter(|list| !list.is_empty()) {
        let nested = list[0]
            .as_array()
            .is_some_and(|row| matches!(row.first(), Some(Value::Array(_))));
        if nested {
            for ring in list.iter() {
                let points = ring.as_array().ok_or_else(|| {
                    ctx.invalid("Each extrude contour needs at least three points")
                })?;
                contours.add_ring(ctx, points.len(), |ctx, i| ctx.point(&points[i]))?;
            }
        } else {
            contours.add_ring(ctx, list.len(), |ctx, i| ctx.point(&list[i]))?;
        }
        return Ok(());
    }
    let at = ctx.at;
    let valid = ctx.vm.rings(profile, at, |vm, ring| {
        contours.add_ring(&mut Context { vm, at }, ring.len(), |ctx, i| {
            if !ring[i].iter().all(|p| p.abs() <= 1e24) {
                return Err(ctx.invalid(RANGE));
            }
            Ok(ring[i])
        })
    })?;
    if !valid {
        return Err(ctx.invalid(
            "extrude expects a nonempty point sequence, an array of contours or a closed SVG path",
        ));
    }
    Ok(())
}

pub(super) fn extrude<H: Host>(
    ctx: &mut Context<'_, H>,
    args: &[Value<H::T>],
) -> Result<Value<H::T>> {
    ctx.arity(args, "extrude", 2, 2)?;
    let depth = ctx.positive(&args[1])?;
    let mut contours = Contours::default();
    read(&mut contours, ctx, &args[0])?;
    contours.extrude(ctx, depth)
}
