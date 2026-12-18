use super::{cross, dot, xyz, Context, RANGE};
use crate::{
    render::{unit_direction, Camera, Lens, View},
    space3d::{project_point, viewport},
    Result, Value,
};

pub(super) fn vector(ctx: &mut Context<'_>, name: &str, args: &[Value]) -> Result<Value> {
    let arity = if name == "normalize" { 1 } else { 2 };
    ctx.arity(args, name, arity, arity)?;
    if name != "dot" {
        ctx.capacity(3, 3)?;
    }
    ctx.charge(
        match name {
            "dot" => 6,
            "normalize" => 8,
            _ => 9,
        },
        192,
    )?;
    let a = ctx.point(&args[0])?;
    if name == "normalize" {
        return Ok(xyz(ctx.unit(a)?));
    }
    let b = ctx.point(&args[1])?;
    if name == "dot" {
        return Ok(Value::Num(dot(a, b)));
    }
    Ok(xyz(cross(a, b)))
}

pub(super) fn project(ctx: &mut Context<'_>, args: &[Value]) -> Result<Value> {
    ctx.arity(args, "project", 2, 2)?;
    let Value::Object(view) = &args[0] else {
        return Err(ctx.error(
            "The first argument to project must be a camera configuration object",
            "E_TYPE",
        ));
    };
    ctx.charge(64, 2048)?;
    let point = ctx.point(&args[1])?;
    let mut camera = Camera {
        eye: [0., 0., 10.],
        target: [0.; 3],
        up: [0., 1., 0.],
        near: 0.01,
        far: 1e9,
        at: ctx.at,
    };
    let (mut fx, mut fy, mut cx, mut cy) = (None, None, None, None);
    let mut bounds = None;
    let mut mode = Some("perspective");
    let view = view.borrow();
    for (key, value) in view.iter() {
        match key.as_str() {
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
                return Err(ctx.error(
                    &format!("project does not support camera field {label}"),
                    "E_TYPE",
                ));
            }
        }
    }
    if bounds.is_none() && !ctx.vm.canvas_active && [fx, fy, cx, cy].iter().any(Option::is_none) {
        return Err(ctx.error(
            "Outside a canvas, project requires viewBox or all four of fx, fy, cx and cy",
            "E_TYPE",
        ));
    }
    let (rect, clip) = viewport(ctx.vm, bounds, ctx.at)?;
    let [x, y, width, height] = rect;
    if width.min(height) <= 0. {
        return Err(ctx.error("3D canvas width and height must be positive", "E_3D"));
    }
    camera.up = unit_direction(camera.up, camera.at).map_err(|e| ctx.error(&e.message, "E_3D"))?;
    if !(1e-15 <= camera.near && camera.near < camera.far) {
        return Err(ctx.error("Expected 1e-15 <= near < far", "E_3D"));
    }
    let ortho = mode == Some("ortho");
    // Match the binary64 value of tan(radians(30)) used by the live camera.
    const TAN_30: f64 = f64::from_bits(0x3fe2_79a7_4590_331c);
    let mut focal = height / (2. * TAN_30);
    if ortho {
        focal /= 10.;
    }
    let lens = Lens {
        fx: fx.unwrap_or(focal),
        fy: fy.unwrap_or(focal),
        cx: cx.unwrap_or(x + width / 2.),
        cy: cy.unwrap_or(y + height / 2.),
        ortho,
    };
    // Check the camera basis before !intrinsic diagnostics.
    let projection =
        View::new(camera, lens, clip.then_some(rect)).map_err(|e| ctx.error(&e.message, "E_3D"))?;
    if !ortho && mode != Some("perspective") {
        return Err(ctx.error("!intrinsic mode must be ortho or perspective", "E_3D"));
    }
    if ([fx, fy, cx, cy].iter().any(Option::is_some) || view.contains_key("mode"))
        && (lens.cx.abs() > 1e24 || lens.cy.abs() > 1e24)
    {
        return Err(ctx.error(RANGE, "E_3D"));
    }
    if lens.fx.min(lens.fy) <= 0. {
        return Err(ctx.error(
            "Focal lengths or orthographic scale factors must be positive",
            "E_3D",
        ));
    }
    project_point(ctx.vm, &projection, point, ctx.at)
}
