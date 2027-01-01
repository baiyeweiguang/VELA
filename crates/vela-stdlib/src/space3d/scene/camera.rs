//! Camera and light settings for the current observation.

use super::faces::unit_normal;
use super::*;
use crate::space3d::projection::{camera_axes, orbit, View};
use std::sync::LazyLock;

pub(crate) fn viewport<H: Host>(
    vm: &H,
    bounds: Option<&Value<H::T>>,
    at: usize,
) -> Result<(Bounds, bool)> {
    if let Some(v) = bounds {
        return Ok((vector(v, at)?, true));
    }
    let mut rect = [0., 0., 300., 150.];
    if !vm.canvas_active() {
        return Ok((rect, false));
    }
    if let Some(v) = vm.canvas().get("viewBox") {
        return Ok((parse_components(&split_xyz(v), at)?, true));
    }
    static LENGTH: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:px)?$").unwrap());
    let mut clip = true;
    for (i, k) in ["width", "height"].iter().enumerate() {
        if let Some(v) = vm.canvas().get(*k).filter(|v| LENGTH.is_match(v)) {
            rect[i + 2] = decimal(v.strip_suffix("px").unwrap_or(v), at)?;
        } else {
            clip = false;
        }
    }
    Ok((rect, clip))
}

/// Explicit host fields take precedence for every declared or inherited view.
pub(super) fn observed<H: Host>(vm: &H, mut camera: Camera) -> Result<Camera> {
    let Some(fields) = vm.options().inputs.camera.as_ref() else {
        return Ok(camera);
    };
    let at = camera.at;
    for key in fields.keys() {
        let v = vm.input().field(key);
        match key.as_str() {
            "eye" => camera.eye = vector(&v, at)?,
            "target" => camera.target = vector(&v, at)?,
            "up" => camera.up = unit_normal(at, vector(&v, at)?)?,
            "near" => camera.near = scalar(&v, at)?,
            "far" => camera.far = scalar(&v, at)?,
            _ => {}
        }
    }
    if !(1e-15 <= camera.near && camera.near < camera.far) {
        return Err(invalid(at, "Expected 1e-15 <= near < far"));
    }
    camera_axes(&camera).map_err(|e| invalid(at, e.message))?;
    Ok(camera)
}

pub(crate) fn default_camera(at: usize) -> Camera {
    Camera {
        eye: [0., 0., 10.],
        target: [0.; 3],
        up: [0., 1., 0.],
        near: 0.01,
        far: 1e9,
        at,
    }
}

pub(crate) fn default_lens([x, y, w, h]: Bounds, at: usize) -> Result<Lens> {
    if w.min(h) <= 0. {
        return Err(invalid(at, "3D canvas width and height must be positive"));
    }
    // tan(pi/6), rounded once to binary64 on every target.
    let f = h / (2. * f64::from_bits(0x3fe279a74590331c));
    Ok(Lens {
        fx: f,
        fy: f,
        cx: x + w / 2.,
        cy: y + h / 2.,
        ortho: false,
    })
}

pub(super) fn defaults(rect: Bounds, at: usize) -> Result<(Camera, Lens)> {
    Ok((default_camera(at), default_lens(rect, at)?))
}

pub(crate) fn project_point<H: Host>(
    vm: &mut H,
    view: &View,
    point: V3,
    at: usize,
) -> Result<Value<H::T>> {
    let p = view.local(point);
    let depth = p[2];
    if !(view.camera.near <= depth && depth <= view.camera.far) {
        return Ok(Value::Null);
    }
    let [u, v, _] = view.project(p).map_err(|e| invalid(e.at, e.message))?;
    let k = if view.lens.ortho { 1. } else { 1. / depth };
    vm.budget().capacity(6, at, 6)?;
    Ok(Value::array(vec![
        Value::Num(u),
        Value::Num(v),
        Value::Num(view.lens.fx * k),
        Value::Num(depth),
        Value::Num(view.lens.fy * k),
        Value::Bool(view.contains(p)),
    ]))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(super) enum OptionGroup {
    Orbit,
    Camera,
    Intrinsic,
    Light,
}
impl OptionGroup {
    fn as_str(self) -> &'static str {
        match self {
            Self::Camera => "camera",
            Self::Orbit => "orbit",
            Self::Intrinsic => "intrinsics",
            Self::Light => "light",
        }
    }
}
pub(super) fn header_values<H: Host>(
    vm: &mut H,
    active: &Active,
    args: crate::binding::Args<H::T>,
    origin: impl Fn(&str, usize) -> usize,
) -> Result<()> {
    let mut groups: [Fields<H::T>; 4] = Default::default();
    for (key, v, at) in args {
        let k = key.ok_or_else(|| {
            invalid(
                at,
                "scene accepts only named attributes and attribute spreads",
            )
        })?;
        let at = origin(&k, at);
        let group = match k.as_str() {
            "orbit" => 0,
            "eye" | "target" | "up" | "near" | "far" => 1,
            "mode" | "fx" | "fy" | "cx" | "cy" => 2,
            "light" | "ambient" | "lights" => 3,
            _ => return Err(invalid(at, format!("scene does not support attribute {k}"))),
        };
        let key = match k.as_str() {
            "orbit" => "angle",
            "light" => "direction",
            k => k,
        };
        groups[group].put(key, v, at);
    }
    for (name, f) in [
        OptionGroup::Orbit,
        OptionGroup::Camera,
        OptionGroup::Intrinsic,
        OptionGroup::Light,
    ]
    .into_iter()
    .zip(groups)
    {
        if let Some((_, &at)) = f.offsets.first() {
            configure(vm, active, name, f, at)?;
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Pose {
    Camera(Camera),
    Lens(Lens),
    Light(V3, f64),
}

fn expand<T: Types>(f: &mut Fields<T>, name: &str, keys: [&str; 3], at: usize) -> Result<()> {
    if let Some(value) = f.pop(name) {
        let pos = f.pos(name, at);
        let v: V3 = vector(&value, pos)?;
        for (key, x) in keys.into_iter().zip(v) {
            if f.attrs.contains_key(key) {
                return Err(Error::new(
                    f.latest(&[name, key], at),
                    "E_DUP_ATTR",
                    format!("Attribute {name} duplicates {key}"),
                ));
            }
            f.put(key, Value::Num(x), pos);
        }
    }
    Ok(())
}

fn settings<T: Types>(
    group: OptionGroup,
    mut f: Fields<T>,
    at: usize,
    default: Lens,
) -> Result<Pose> {
    let name = group.as_str();
    let pose = match group {
        OptionGroup::Camera => {
            if f.args.len() == 1 && matches!(f.args[0], Value::Array(_)) {
                let n = match &f.args[0] {
                    Value::Array(a) => a.borrow().len(),
                    _ => 0,
                };
                f.args = if n == 6 {
                    vector::<6, _>(&f.args[0], at)?.map(Value::Num).to_vec()
                } else {
                    vector::<3, _>(&f.args[0], at)?.map(Value::Num).to_vec()
                };
            }
            expand(&mut f, "eye", ["ex", "ey", "ez"], at)?;
            expand(&mut f, "target", ["tx", "ty", "tz"], at)?;
            let values = f.bind(
                name,
                "ex ey ez tx ty tz",
                Some(&[0., 0., 10., 0., 0., 0.]),
                at,
            )?;
            let eye = numbers(&values[..3], at)?;
            let target = numbers(&values[3..], at)?;
            let up_at = f.pos("up", at);
            let up = f
                .pop("up")
                .map_or(Ok([0., 1., 0.]), |v| vector(&v, up_at))?;
            let up = unit_normal(up_at, up)?;
            let near = f.scalar("near", 0.01, at)?;
            let far = f.scalar("far", 1e9, at)?;
            if !(1e-15 <= near && near < far) {
                let pos = if near < 1e-15 {
                    f.pos("near", at)
                } else {
                    f.latest(&["near", "far"], at)
                };
                return Err(invalid(pos, "Expected 1e-15 <= near < far"));
            }
            let camera = Camera {
                eye,
                target,
                up,
                near,
                far,
                at,
            };
            camera_axes(&camera).map_err(|e| {
                let keys = ["ex", "ey", "ez", "tx", "ty", "tz", "up"];
                invalid(
                    f.latest(&keys[..if eye == target { 6 } else { 7 }], at),
                    e.message,
                )
            })?;
            Pose::Camera(camera)
        }
        OptionGroup::Intrinsic => {
            let mode = if matches!(
                f.args.first().and_then(Value::as_str),
                Some("ortho" | "perspective")
            ) {
                if f.attrs.contains_key("mode") {
                    return Err(Error::new(
                        f.pos("mode", at),
                        "E_DUP_ATTR",
                        "Attribute mode conflicts with a positional argument",
                    ));
                }
                f.args.remove(0)
            } else {
                f.pop("mode").unwrap_or(Value::Str("perspective".into()))
            };
            let ortho = match mode.as_str() {
                Some("ortho") => true,
                Some("perspective") => false,
                _ => {
                    return Err(invalid(
                        f.pos("mode", at),
                        "intrinsic mode must be ortho or perspective",
                    ))
                }
            };
            let focal = if ortho { default.fx / 10. } else { default.fx };
            let values = f.bind(
                name,
                "fx fy cx cy",
                Some(&[focal, focal, default.cx, default.cy]),
                at,
            )?;
            let [fx, fy, cx, cy] = numbers(&values, at)?;
            if fx.min(fy) <= 0. {
                return Err(invalid(
                    f.pos(if fx <= 0. { "fx" } else { "fy" }, at),
                    "Focal lengths or orthographic scale factors must be positive",
                ));
            }
            Pose::Lens(Lens {
                fx,
                fy,
                cx,
                cy,
                ortho,
            })
        }
        OptionGroup::Light => {
            if f.args.len() == 1 && matches!(f.args[0], Value::Array(_)) {
                f.args = vector::<3, _>(&f.args[0], at)?.map(Value::Num).to_vec();
            }
            expand(&mut f, "direction", ["x", "y", "z"], at)?;
            let values = f.bind(name, "x y z", None, at)?;
            let keys = ["x", "y", "z"];
            let mut axis = [0.; 3];
            for i in 0..3 {
                axis[i] = scalar(&values[i], f.pos(keys[i], at))?;
            }
            let axis = unit_normal(f.latest(&keys, at), axis)?;
            let ambient = f.scalar("ambient", 0.25, at)?;
            if !(0.0..=1.0).contains(&ambient) {
                return Err(invalid(
                    f.pos("ambient", at),
                    "ambient must be between 0 and 1",
                ));
            }
            Pose::Light(axis, ambient)
        }
        _ => return Err(invalid(at, format!("Unsupported 3D setting {name}"))),
    };
    f.reject(at)?;
    Ok(pose)
}

pub(super) fn configure<H: Host>(
    vm: &mut H,
    active: &Active,
    group: OptionGroup,
    mut f: Fields<H::T>,
    at: usize,
) -> Result<()> {
    let name = group.as_str();
    let default = {
        let mut c = active.borrow_mut();
        if c.started {
            return Err(invalid(
                at,
                format!("{name} must precede all 3D primitives"),
            ));
        }
        if !c.seen.insert(group) {
            return Err(invalid(
                at,
                format!("Duplicate {name} declaration in the same scene block"),
            ));
        }
        c.default_lens
    };
    if group == OptionGroup::Light {
        if let Some(value) = f.pop("lights") {
            let pos = f.pos("lights", at);
            if !f.args.is_empty() || !f.attrs.is_empty() {
                return Err(invalid(
                    pos,
                    "lights cannot be combined with a single directional light or ambient",
                ));
            }
            let rig = materials::rig(vm, &value, pos)?;
            active.borrow_mut().lighting.rig = Some(rig);
            return Ok(());
        }
    }
    if f.args.iter().chain(f.attrs.values()).any(Value::callable) {
        return Err(invalid(at, format!("{name} requires current values. Use an expression of time, for example orbit:90*time")));
    }
    let mut c = active.borrow_mut();
    if group == OptionGroup::Orbit {
        let arg = f.bind(name, "angle", None, at)?;
        let angle = scalar(&arg[0], f.pos("angle", at))?;
        f.reject(at)?;
        c.pose_angle = Some(angle);
        c.scene.camera = orbit(&c.scene.camera, rotation(angle));
        return Ok(());
    }
    match settings(group, f, at, default)? {
        Pose::Camera(camera) => {
            let camera = observed(vm, camera)?;
            c.scene.camera = match c.pose_angle {
                Some(angle) => orbit(&camera, rotation(angle)),
                None => camera,
            };
        }
        Pose::Lens(lens) => c.scene.lens = lens,
        Pose::Light(n, a) => c.lighting.simple = Some((n, a)),
    }
    Ok(())
}
