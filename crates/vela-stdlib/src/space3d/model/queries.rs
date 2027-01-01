use super::{cross, dot, Context, Model, RANGE};
use crate::{binding::Host, value::Value};
use crate::{
    space3d::scene::{default_camera, default_lens, project_point, viewport},
    space3d::{unit_direction, Lens, View},
    Error, Result,
};

pub(super) fn vector<H: Host>(
    ctx: &mut Context<'_, H>,
    name: &str,
    args: &[Value<H::T>],
) -> Result<Value<H::T>> {
    let (arity, steps) = match name {
        "normalize" => (1, 8),
        "dot" => (2, 6),
        _ => (2, 9),
    };
    ctx.arity(args, name, arity, arity)?;
    if name != "dot" {
        ctx.capacity(3, 3)?
    }
    ctx.charge(steps, 192)?;
    let a = ctx.point(&args[0])?;
    if name == "normalize" {
        return Ok(Context::<H>::vertex(ctx.unit(a)?));
    }
    let b = ctx.point(&args[1])?;
    if name == "dot" {
        return Ok(Value::Num(dot(a, b)));
    }
    Ok(Context::<H>::vertex(cross(a, b)))
}

pub(super) fn project<H: Host>(
    ctx: &mut Context<'_, H>,
    args: &[Value<H::T>],
) -> Result<Value<H::T>> {
    ctx.arity(args, "project", 2, 2)?;
    let Value::Object(view) = &args[0] else {
        return Err(
            ctx.invalid("The first argument to project must be a camera configuration object")
        );
    };
    ctx.charge(64, 2048)?;
    let point = ctx.point(&args[1])?;
    let mut camera = default_camera(ctx.at);
    let (mut fx, mut fy, mut cx, mut cy) = (None, None, None, None);
    let mut angle = 0.;
    let mut bounds = None;
    let mut mode = Some("perspective");
    let view = view.borrow();
    for (key, value) in view.iter() {
        match key.as_str() {
            "orbit" => angle = ctx.number(value)?,
            "eye" => camera.eye = ctx.point(value)?,
            "target" => camera.target = ctx.point(value)?,
            "up" => camera.up = ctx.point(value)?,
            "near" => camera.near = ctx.number(value)?,
            "far" => camera.far = ctx.number(value)?,
            "fx" => fx = Some(ctx.number(value)?),
            "fy" => fy = Some(ctx.number(value)?),
            "cx" => cx = Some(ctx.number(value)?),
            "cy" => cy = Some(ctx.number(value)?),
            "mode" => mode = value.as_str(),
            "viewBox" => {
                if let Value::Str(text) = value {
                    let size = text.chars().count();
                    ctx.charge(size, 32 * size)?;
                } else {
                    ctx.point::<4>(value)?;
                }
                bounds = Some(value);
            }
            field => {
                let label: String = field.chars().take(64).collect();
                return Err(ctx.invalid(format!("project does not support camera field {label}")));
            }
        }
    }
    if bounds.is_none() && !ctx.vm.canvas_active() && [fx, fy, cx, cy].iter().any(Option::is_none) {
        return Err(ctx.invalid(
            "Outside a canvas, project requires viewBox or all four of fx, fy, cx and cy",
        ));
    }
    let (rect, clip) = viewport(ctx.vm, bounds, ctx.at)?;
    let default = default_lens(rect, ctx.at)?;
    let invalid = |msg: &str| Error::new(ctx.at, "E_3D", msg);
    camera.up = unit_direction(camera.up, camera.at).map_err(|e| invalid(&e.message))?;
    if !(1e-15 <= camera.near && camera.near < camera.far) {
        return Err(invalid("Expected 1e-15 <= near < far"));
    }
    let ortho = mode == Some("ortho");
    let focal = if ortho { default.fx / 10. } else { default.fx };
    let lens = Lens {
        fx: fx.unwrap_or(focal),
        fy: fy.unwrap_or(focal),
        cx: cx.unwrap_or(default.cx),
        cy: cy.unwrap_or(default.cy),
        ortho,
    };
    // Check the camera basis before intrinsic diagnostics.
    if angle != 0. {
        use crate::space3d::projection::{orbit, rotation};
        camera = orbit(&camera, rotation(angle));
    }
    let projection =
        View::new(camera, lens, clip.then_some(rect)).map_err(|e| invalid(&e.message))?;
    if !ortho && mode != Some("perspective") {
        return Err(invalid("intrinsic mode must be ortho or perspective"));
    }
    if ([fx, fy, cx, cy].iter().any(Option::is_some) || view.contains_key("mode"))
        && (lens.cx.abs() > 1e24 || lens.cy.abs() > 1e24)
    {
        return Err(invalid(RANGE));
    }
    if lens.fx.min(lens.fy) <= 0. {
        return Err(invalid(
            "Focal lengths or orthographic scale factors must be positive",
        ));
    }
    project_point(ctx.vm, &projection, point, ctx.at)
}
