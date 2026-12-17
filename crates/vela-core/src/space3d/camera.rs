//! Camera and light settings, including snapshots of mutable callback results.

use super::faces::unit_normal;
use super::*;
use crate::render::{camera_axes, orbit, View};

pub(crate) fn viewport(vm: &Vm, bounds: Option<&Value>, at: usize) -> Result<(Bounds, bool)> {
    if let Some(v) = bounds {
        return Ok((vector(v, at)?, true));
    }
    let mut rect = [0., 0., 300., 150.];
    if !vm.canvas_active {
        return Ok((rect, false));
    }
    if let Some(v) = vm.canvas.get("viewBox") {
        return Ok((parse_components(&split_xyz(v), at)?, true));
    }
    static LENGTH: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:px)?$").unwrap());
    let mut clip = true;
    for (i, k) in ["width", "height"].iter().enumerate() {
        if let Some(v) = vm.canvas.get(*k).filter(|v| LENGTH.is_match(v)) {
            rect[i + 2] = decimal(v.strip_suffix("px").unwrap_or(v), at)?;
        } else {
            clip = false;
        }
    }
    Ok((rect, clip))
}

pub(super) fn defaults([x, y, w, h]: Bounds, at: usize) -> Result<(Camera, Lens)> {
    if w.min(h) <= 0. {
        return Err(invalid(at, "3D canvas width and height must be positive"));
    }
    let camera = Camera {
        eye: [0., 0., 10.],
        target: [0.; 3],
        up: [0., 1., 0.],
        near: 0.01,
        far: 1e9,
        at,
    };
    // tan(pi/6), rounded once to binary64 on every target.
    let f = h / (2. * f64::from_bits(0x3fe279a74590331c));
    Ok((
        camera,
        Lens {
            fx: f,
            fy: f,
            cx: x + w / 2.,
            cy: y + h / 2.,
            ortho: false,
        },
    ))
}

pub(crate) fn project_point(vm: &mut Vm, view: &View, point: V3, at: usize) -> Result<Value> {
    let p = view.local(point);
    let depth = p[2];
    if !(view.camera.near <= depth && depth <= view.camera.far) {
        return Ok(Value::Null);
    }
    let [u, v, _] = view.project(p).map_err(|e| invalid(e.at, e.message))?;
    let k = if view.lens.ortho { 1. } else { 1. / depth };
    vm.capacity(6, at, 6)?;
    Ok(Value::array(vec![
        Value::Num(u),
        Value::Num(v),
        Value::Num(view.lens.fx * k),
        Value::Num(depth),
        Value::Num(view.lens.fy * k),
        Value::Bool(view.contains(p)),
    ]))
}

pub(crate) fn live_project(vm: &mut Vm, args: &[Value], at: usize) -> Result<Value> {
    if !vm.canvas_active {
        return Err(invalid(at, "Call camera.project inside an svg canvas"));
    }
    if !matches!(args.len(), 1 | 2) {
        return Err(invalid(
            at,
            "camera.project expects [x,y,z] and an optional orbit angle",
        ));
    }
    vm.charge(at, 32, 768)?;
    let point = vector(&args[0], at)?;
    let angle = args.get(1).map_or(Ok(0.), |v| scalar(v, at))?;
    let (mut camera, lens, viewport) =
        if let Some(active) = vm.space.active.as_ref().or(vm.space.panel.as_ref()) {
            let c = active.borrow();
            let (camera, lens) = c.pose(c.sample_index.unwrap_or(0));
            (camera, lens, c.scene.viewport)
        } else if let Some(last) = vm.space.last {
            last
        } else {
            let c = Collection::new(vm, at)?;
            let pose = (c.scene.camera, c.scene.lens, c.scene.viewport);
            vm.space.last = Some(pose);
            pose
        };
    // Keep scene and query rotations separate at binary64 clip boundaries.
    if angle != 0. {
        camera = orbit(&camera, rotation(angle));
    }
    let view = View::new(camera, lens, viewport).map_err(|e| invalid(e.at, e.message))?;
    project_point(vm, &view, point, at)
}

pub(super) fn header(vm: &mut Vm, active: &Active, fields: &[Field], env: &Env) -> Result<()> {
    let mut groups: [Fields; 4] = Default::default();
    for (key, v, at) in vm.fields(fields, env)? {
        let k = key.ok_or_else(|| {
            invalid(
                at,
                "!space3d accepts only named attributes and attribute spreads",
            )
        })?;
        let at = key_offset(fields, &k, at);
        let group = match k.as_str() {
            "orbit" | "dur" | "samples" | "keyTimes" | "repeatCount" => 0,
            "eye" | "target" | "up" | "near" | "far" => 1,
            "mode" | "fx" | "fy" | "cx" | "cy" => 2,
            "light" | "ambient" | "lights" => 3,
            _ => {
                return Err(invalid(
                    at,
                    format!("!space3d does not support attribute {k}"),
                ))
            }
        };
        let key = match k.as_str() {
            "orbit" => "angle",
            "light" => "direction",
            k => k,
        };
        groups[group].put(key, v, at);
    }
    for (name, mut f) in ["!orbit", "!camera", "!intrinsic", "!light"]
        .into_iter()
        .zip(groups)
    {
        if let Some((_, &at)) = f.offsets.first() {
            if name == "!orbit" && !f.attrs.contains_key("angle") {
                f.put("angle", Value::Num(0.), at);
            }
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

fn expand(f: &mut Fields, name: &str, keys: [&str; 3], at: usize) -> Result<()> {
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

fn settings(name: &str, mut f: Fields, at: usize, default: Lens) -> Result<Pose> {
    let pose = match name {
        "!camera" => {
            if f.args.len() == 1 && matches!(f.args[0], Value::Array(_)) {
                let n = match &f.args[0] {
                    Value::Array(a) => a.borrow().len(),
                    _ => 0,
                };
                f.args = if n == 6 {
                    vector::<6>(&f.args[0], at)?.map(Value::Num).to_vec()
                } else {
                    vector::<3>(&f.args[0], at)?.map(Value::Num).to_vec()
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
        "!intrinsic" => {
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
                        "!intrinsic mode must be ortho or perspective",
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
        "!light" => {
            if f.args.len() == 1 && matches!(f.args[0], Value::Array(_)) {
                f.args = vector::<3>(&f.args[0], at)?.map(Value::Num).to_vec();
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

fn snapshot(vm: &mut Vm, v: &Value, args: &[Value], at: usize) -> Result<Value> {
    let value = if v.callable() {
        vm.call(v.clone(), args.to_vec(), at)?
    } else {
        v.clone()
    };
    if let Value::Array(a) = value {
        let values = a.borrow();
        if !matches!(values.len(), 3 | 6) {
            return Err(invalid(
                at,
                "3D sampling accepts only three-component vectors or six-component camera values",
            ));
        }
        Ok(Value::array(values.clone()))
    } else {
        Ok(value)
    }
}

pub(super) fn configure(
    vm: &mut Vm,
    active: &Active,
    name: &str,
    mut f: Fields,
    at: usize,
) -> Result<()> {
    let default = {
        let mut c = active.borrow_mut();
        if c.started {
            return Err(invalid(
                at,
                format!("{name} must precede all 3D primitives"),
            ));
        }
        if !c.seen.insert(name.into()) {
            return Err(invalid(
                at,
                format!("Duplicate {name} declaration in the same !space3d block"),
            ));
        }
        c.default_lens
    };
    if name == "!light" {
        if let Some(value) = f.pop("lights") {
            let pos = f.pos("lights", at);
            if !f.args.is_empty() || !f.attrs.is_empty() {
                return Err(invalid(
                    pos,
                    "lights cannot be combined with a single directional light or ambient",
                ));
            }
            let rigs = if value.callable() {
                clock::sample(vm, active, pos, "lights", |vm, _, args| {
                    let fields = vm.call(value.clone(), args.to_vec(), pos)?;
                    materials::rig(vm, &fields, pos)
                })?
            } else {
                vec![materials::rig(vm, &value, pos)?]
            };
            active.borrow_mut().lighting.rigs = rigs;
            return Ok(());
        }
    }
    let callback = f
        .args
        .iter()
        .any(Value::callable)
        .then_some(at)
        .or_else(|| {
            f.attrs
                .iter()
                .find_map(|(k, v)| v.callable().then(|| f.pos(k, at)))
        });
    if name == "!orbit" {
        if let Some(pos) = callback {
            return Err(invalid(
                pos,
                "!orbit expects a fixed angle. Use a !camera function for a custom trajectory",
            ));
        }
        let angle = if !f.args.is_empty() || f.attrs.contains_key("angle") {
            scalar(&f.bind(name, "angle", None, at)?[0], f.pos("angle", at))?
        } else {
            360.
        };
        clock::configure(vm, active, angle, &mut f, at)?;
        return f.reject(at);
    }
    let poses = if let Some(pos) = callback {
        clock::sample(vm, active, pos, name, |vm, _, args| {
            let mut frame = f.clone();
            for v in &mut frame.args {
                *v = snapshot(vm, v, args, at)?;
            }
            for (key, v) in &mut frame.attrs {
                *v = snapshot(vm, v, args, f.pos(key, at))?;
            }
            settings(name, frame, at, default)
        })?
    } else {
        vec![settings(name, f, at, default)?]
    };
    let mut c = active.borrow_mut();
    for (i, p) in poses.into_iter().enumerate() {
        match p {
            Pose::Camera(camera) => {
                if i == 0 {
                    c.scene.camera = camera;
                }
                if callback.is_some() {
                    c.scene.cameras.push(camera);
                }
            }
            Pose::Lens(lens) => {
                if i == 0 {
                    c.scene.lens = lens;
                }
                if callback.is_some() {
                    c.scene.lenses.push(lens);
                }
            }
            Pose::Light(n, a) => c.lighting.simple.push((n, a)),
        }
    }
    Ok(())
}
