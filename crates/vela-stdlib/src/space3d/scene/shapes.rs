//! Resolve group inheritance, bind each primitive's positional and named
//! fields and snapshot the SVG styles before any subsequent VM statement.

use super::materials::Material;
use super::*;
use crate::space3d::projection::{Kind, Shape, Strip};

const PAINT: &[&str] = &[
    "fill",
    "stroke",
    "stroke-width",
    "stroke-linejoin",
    "stroke-linecap",
    "stroke-miterlimit",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-opacity",
    "opacity",
    "color",
    "class",
    "id",
    "vector-effect",
    "font-size",
    "font-family",
    "font-weight",
    "font-style",
    "text-anchor",
    "dominant-baseline",
];

fn signature(name: &str, at: usize) -> Result<(Kind, &'static str)> {
    Ok(match name {
        "line" => (Kind::Line, "x1 y1 z1 x2 y2 z2"),
        "polyline" => (Kind::Polyline, "points"),
        "polygon" => (Kind::Polygon, "points"),
        "mesh" => (Kind::Mesh, "vertices faces"),
        "rect" | "plane" => (Kind::Rect, "x y z width height"),
        "circle" => (Kind::Circle, "cx cy cz r"),
        "ellipse" => (Kind::Ellipse, "cx cy cz rx ry"),
        "point" => (Kind::Point, "x y z"),
        "text" => (Kind::Text, "x y z"),
        "g" => (Kind::default(), ""),
        _ => return Err(invalid(at, format!("Unsupported 3D primitive {name}"))),
    })
}

fn style_value<H: Host>(
    vm: &mut H,
    kind: &str,
    name: &str,
    value: &Value<H::T>,
    at: usize,
) -> Result<String> {
    if name == "stroke-dasharray" {
        if let Value::Array(data) = value {
            let text = H::array_value(kind, name, &data.borrow(), at)?;
            return vm.svg_value(&Value::Str(text), at);
        }
    }
    vm.svg_value(value, at)
}

fn group_indices<H: Host>(
    vm: &mut H,
    mut value: Value<H::T>,
    count: usize,
    at: usize,
) -> Result<Strip> {
    let len = match &value {
        Value::Array(a) => Some(a.borrow().len()),
        Value::Typed(a) => Some(a.len()),
        _ => None,
    };
    if len != Some(count) {
        return Err(invalid(
            at,
            "mesh groups requires one nonnegative integer index per face",
        ));
    }
    if matches!(value, Value::Typed(_)) {
        unpack(vm, "groups", &mut value, at)?;
    } else {
        vm.budget().charge(at, count, 32 * count)?;
    }
    value
        .items()
        .unwrap()
        .iter()
        .map(|v| {
            v.as_num()
                .filter(|x| x.trunc() == *x && (0.0..9007199254740992.).contains(x))
                .map(|x| x as usize)
                .ok_or_else(|| invalid(at, "mesh groups indices must be nonnegative safe integers"))
        })
        .collect()
}

fn lines<H: Host>(
    vm: &mut H,
    shape: &mut Shape,
    style: &mut ShapeStyle,
    f: &mut Fields<H::T>,
    faces: usize,
    mode: &str,
) -> Result<()> {
    let at = shape.at;
    if mode == "wireframe" {
        return Err(invalid(
            at,
            "Contours and hidden lines require mode=solid or mode=hidden",
        ));
    }
    let lines = &mut shape.contours;
    if let Some(value) = f.pop("contours") {
        let invalid_kind = || {
            invalid(
                at,
                "contours must be a combination of silhouette, border, crease and material",
            )
        };
        let kinds = match value {
            Value::Str(text) => text
                .split_whitespace()
                .map(|s| Value::Str(s.into()))
                .collect(),
            Value::Array(items) => items.borrow().clone(),
            _ => return Err(invalid_kind()),
        };
        if kinds.is_empty() {
            return Err(invalid_kind());
        }
        for kind in kinds {
            match kind.as_str() {
                Some("silhouette") => lines.silhouette = true,
                Some("border") => lines.border = true,
                Some("crease") => lines.crease = true,
                Some("material") => lines.material = true,
                _ => return Err(invalid_kind()),
            }
        }
        if lines.material && lines.groups.is_empty() {
            lines.groups.resize(faces, 0);
        }
    }
    let mut angle = 30.;
    if let Some(v) = f.pop("creaseAngle") {
        angle = scalar(&v, at)?;
        if !lines.crease || !(0.0..=180.0).contains(&angle) {
            return Err(invalid(
                at,
                "creaseAngle requires crease contours and a threshold from 0 to 180 degrees",
            ));
        }
    }
    lines.crease_cosine = (angle * std::f64::consts::PI / 180.).cos();
    if let Some(value) = f.pop("hiddenStyle") {
        let allowed = [
            "stroke",
            "stroke-width",
            "stroke-dasharray",
            "stroke-dashoffset",
            "stroke-opacity",
            "stroke-linecap",
            "stroke-linejoin",
            "opacity",
            "class",
            "color",
            "vector-effect",
        ];
        for (key, v) in materials::fields(&value, &allowed, "hiddenStyle", at)? {
            let text = style_value(vm, "mesh", &key, &v, at)?;
            style.hidden_style.insert(key, text);
        }
        lines.hidden = true;
    }
    style
        .style
        .entry("stroke".into())
        .or_insert_with(|| "currentColor".into());
    Ok(())
}

fn flag<T: Types>(value: Option<Value<T>>, at: usize) -> Result<bool> {
    match value {
        Some(Value::Bool(b)) => Ok(b),
        Some(Value::Str(s)) if matches!(s.as_str(), "true" | "false") => Ok(s == "true"),
        None => Ok(false),
        _ => Err(invalid(
            at,
            "castShadow and receiveShadow must be true or false",
        )),
    }
}

fn options<H: Host>(
    vm: &mut H,
    shape: &mut Shape,
    style: &mut ShapeStyle,
    f: &mut Fields<H::T>,
    faces: &[Strip],
    mode: &str,
) -> Result<Vec<Material>> {
    let at = shape.at;
    let mesh = shape.kind == Kind::Mesh;
    let fill = style.style.get("fill").map_or("#000", String::as_str);
    if mesh {
        if let Some(raw) = f.pop("groups") {
            shape.contours.groups = group_indices(vm, raw, faces.len(), at)?;
        }
    }
    let mut materials = vec![];
    if f.attrs.contains_key("material") || (mesh && f.attrs.contains_key("materials")) {
        if faces.is_empty() || mode != "solid" || fill == "none" {
            return Err(invalid(at, "Materials require filled faces"));
        }
        let rows = if let Some(v) = f.pop("material") {
            vec![v]
        } else {
            f.pop("materials")
                .and_then(|v| v.items())
                .unwrap_or_default()
        };
        if rows.is_empty() {
            return Err(invalid(
                at,
                "materials must be a nonempty array of materials",
            ));
        }
        vm.budget().charge(at, 4 * rows.len(), 256 * rows.len())?;
        for row in rows {
            materials.push(Material::from(&row, fill, at)?);
        }
        if materials.len() > 1 && shape.contours.groups.is_empty() {
            if materials.len() != faces.len() {
                return Err(invalid(
                    at,
                    "Provide one material per face or use groups to select materials",
                ));
            }
            shape.contours.groups = (0..faces.len()).collect();
        }
    }
    if mesh
        && ["contours", "creaseAngle", "hiddenStyle"]
            .iter()
            .any(|k| f.attrs.contains_key(*k))
    {
        lines(vm, shape, style, f, faces.len(), mode)?;
    }
    if shape.contours.textured && !shape.contours.groups.is_empty() {
        let n = faces.iter().map(|face| face.len() - 2).sum();
        vm.budget().charge(at, n, 8 * n)?;
        shape.contours.groups = shape
            .contours
            .groups
            .iter()
            .zip(faces)
            .flat_map(|(&group, face)| std::iter::repeat_n(group, face.len() - 2))
            .collect();
    }
    style.shadow = flag(f.pop("castShadow"), at)?;
    style.receiver = flag(f.pop("receiveShadow"), at)?;
    let none = style.style.get("fill").is_some_and(|s| s == "none");
    if style.shadow && (faces.is_empty() || mode == "wireframe" || (!mesh && none)) {
        return Err(invalid(at, "castShadow requires an occluding face"));
    }
    if style.receiver
        && (!matches!(shape.kind, Kind::Rect | Kind::Polygon | Kind::Mesh)
            || faces.len() != 1
            || shape.contours.textured
            || mode != "solid"
            || none)
    {
        return Err(invalid(at, "receiveShadow requires a single filled plane"));
    }
    Ok(materials)
}

type Paint<T> = IndexMap<String, (Value<T>, usize)>;
type Input<T> = (Fields<T>, Paint<T>, crate::binding::Origins, usize);
fn put<H: Host>(
    vm: &mut H,
    f: &mut Fields<H::T>,
    paint: &mut Paint<H::T>,
    k: String,
    v: Value<H::T>,
    key: usize,
    pos: usize,
) -> Result<()> {
    // Validate scalar paint even when overridden, deferring the final dash array.
    if PAINT.contains(&k.as_str()) {
        let v = if k == "stroke-dasharray" && matches!(v, Value::Array(_)) {
            v
        } else {
            Value::Str(vm.svg_value(&v, pos)?)
        };
        paint.insert(k, (v, pos));
    } else {
        f.put(&k, v, key);
    }
    Ok(())
}

pub(super) fn object<H: Host>(
    vm: &mut H,
    name: &str,
    at: usize,
    file: usize,
    mut attrs: IndexMap<String, Value<H::T>>,
    record: Value<H::T>,
    submission: crate::binding::Submission,
) -> Result<Flow<H::T>> {
    let id = record.identity();
    let body = match name {
        "g" => attrs.shift_remove("children"),
        "plane" | "mesh" => attrs.shift_remove("texture"),
        "text" => attrs.shift_remove("text"),
        _ => None,
    };
    let caller = submission.site;
    let (file, at) = if id.and_then(|i| data::producer(vm, Some(i))).is_none() {
        caller.as_ref().map_or((file, at), |(f, p, _)| (*f, *p))
    } else {
        (file, at)
    };
    bind(
        vm,
        name,
        at,
        body.as_ref(),
        id,
        submission.trace,
        submission.placement,
        |vm, _| {
            let mut f = Fields::default();
            let mut paint = IndexMap::new();
            let mut origins = IndexMap::new();
            for (key, v) in attrs {
                let pos = id
                    .and_then(|i| vm.state().origins.get(&i))
                    .filter(|_| data::producer(vm, id).is_some())
                    .and_then(|s| s.fields.get(&key).copied())
                    .or_else(|| vm.argument_field(&record, &key))
                    .unwrap_or(at);
                origins.insert(
                    key.clone(),
                    crate::svg::FieldOrigin {
                        kind: "argument".into(),
                        at: pos,
                        value: pos,
                        binding: None,
                        path: None,
                        overrides: 0,
                        argument: Some((file, pos)),
                    },
                );
                put(vm, &mut f, &mut paint, key, v, pos, pos)?;
            }
            Ok((f, paint, origins, file))
        },
    )
    .map_err(|mut err| {
        err.file.get_or_insert(file);
        if let Some((f, p, tag)) = caller {
            if !err.details.contains_key("node") {
                if err.at == at && err.code == "E_3D" {
                    err.at = p;
                    err.file = Some(f);
                }
                let mut node = vm.position(f, p);
                node["name"] = tag.into();
                err.details.insert("node".into(), node);
                if err.stack.is_empty() {
                    err.stack = submission.calls;
                    err.call_files = submission.files;
                }
            }
        }
        err
    })
}

fn bind<H: Host>(
    vm: &mut H,
    name: &str,
    at: usize,
    body: Option<&Value<H::T>>,
    id: Option<usize>,
    trace: Vec<usize>,
    placement: Option<std::sync::Arc<crate::value::Placement>>,
    input: impl FnOnce(&mut H, &str) -> Result<Input<H::T>>,
) -> Result<Flow<H::T>> {
    let active = vm
        .state()
        .active
        .clone()
        .ok_or_else(|| invalid(at, "Expected an active 3D scene"))?;
    let mut scope = active.borrow().scope.clone();
    if scope.text.is_some() {
        return Err(invalid(at, "Unexpected nested text"));
    }
    let (kind, sig) = signature(name, at)?;
    let (mut f, paint, origins, file) = input(vm, sig)?;
    for (k, (v, pos)) in paint {
        let text = if let Value::Str(text) = v {
            text
        } else {
            style_value(vm, name, &k, &v, pos)?
        };
        scope.style.insert(k, text);
    }
    active.borrow_mut().started = true;
    vm.budget().charge(at, 1, 384)?;
    let mut values = f.bind(name, sig, None, at)?;
    scope.local = IDENTITY;
    if let Some(value) = f.pop("transform") {
        transform::apply(vm, &mut scope, value, f.pos("transform", at))?;
    }
    if name == "g" {
        f.reject(at)?;
        let Some(Value::Array(children)) = body else {
            return Err(invalid(at, "A group requires an array of children"));
        };
        if scope.scopes.len() >= vm.budget().limits.depth.min(128) {
            return Err(vm.budget().exceeded(at, "depth", scope.scopes.len() + 1));
        }
        let id = scope.style.shift_remove("id");
        let previous = {
            let mut c = active.borrow_mut();
            c.next_scope += 1;
            let key = c.next_scope;
            scope.scopes.push(key);
            if let Some(id) = id {
                let mut group = Node::new("g", at);
                group.attrs.insert("id".into(), id);
                group.fields = origins;
                group.file = vm.file();
                group.calls.clone_from(&vm.stack());
                group.call_files.clone_from(&vm.call_files());
                group.trace = trace;
                let ancestors = scope
                    .scopes
                    .iter()
                    .copied()
                    .filter(|s| c.named_groups.contains_key(s))
                    .collect();
                c.named_groups.insert(key, (group, ancestors));
            }
            scope.group = true;
            std::mem::replace(&mut c.scope, scope)
        };
        let flow = stacker::maybe_grow(128 << 10, 2 << 20, || {
            for (index, child) in children.borrow().iter().enumerate() {
                let trace = vm.submission(body.unwrap(), index, child);
                data::draw_record(vm, child, at, trace)?;
            }
            Ok(Flow::Next)
        });
        active.borrow_mut().scope = previous;
        return flow;
    }
    let mesh = kind == Kind::Mesh;
    let textured = mesh && (f.attrs.contains_key("uv") || body.is_some());
    if body.is_some() && !matches!(name, "text" | "plane" | "mesh") {
        return Err(invalid(at, format!("3D {name} does not accept children")));
    }
    let mode =
        if mesh { f.pop("mode") } else { None }.unwrap_or_else(|| Value::Str("solid".into()));
    let mode = mode
        .as_str()
        .filter(|x| matches!(*x, "solid" | "wireframe" | "hidden"))
        .ok_or_else(|| {
            invalid(
                f.pos("mode", at),
                "mesh mode must be solid, hidden or wireframe",
            )
        })?;
    if textured && (mode != "solid" || !f.attrs.contains_key("uv") || body.is_none()) {
        return Err(invalid(
            at,
            "A mesh texture requires mode=solid, uv and a texture fragment",
        ));
    }
    if mesh {
        for (value, key) in values.iter_mut().zip(["vertices", "faces"]) {
            unpack(vm, key, value, f.pos(key, at))?;
        }
        for k in ["edges", "uv"] {
            let pos = f.pos(k, at);
            if let Some(value) = f.attrs.get_mut(k) {
                unpack(vm, k, value, pos)?;
            }
        }
    }
    let mut style = ShapeStyle {
        file,
        kind: name.into(),
        style: scope.style.clone(),
        scopes: scope.scopes.clone(),
        calls: vm.stack().clone(),
        ..Default::default()
    };
    let mut call_files = vm.call_files().clone();
    if let Some((calls, files)) = super::data::producer(vm, id) {
        style.calls.extend_from_slice(calls);
        call_files.extend_from_slice(files);
    }
    let mut shape = Shape {
        at,
        kind,
        ..Default::default()
    };
    if name == "plane" {
        let (panel, flow) = panels::collect(vm, body, &values, &mut style.style, &mut f, at, None)?;
        if !matches!(flow, Flow::Next) {
            return Ok(flow);
        }
        style.panel = Some(panel);
    }
    let attr = |k: &str, default: &str| {
        style
            .style
            .get(k)
            .or_else(|| vm.canvas().get(k))
            .is_none_or(|x| x == default)
    };
    shape.simple_stroke = !vm.canvas().contains_key("class")
        && !vm.canvas().contains_key("style")
        && !style.style.contains_key("class")
        && attr("stroke-dasharray", "none");
    shape.round_cap = style
        .style
        .get("stroke-linecap")
        .is_some_and(|v| v == "round");
    if mesh && shape.round_cap && !attr("stroke-linejoin", "round") {
        shape.simple_stroke = false;
    }
    shape.paint_server = ["fill", "stroke"]
        .iter()
        .any(|k| style.style.get(*k).is_some_and(|v| v.contains("url(")));
    shape.contours.textured = textured;

    let mut faces = mesh::geometry(
        vm,
        &mut shape,
        &values,
        &mut f,
        &scope.world,
        &mut active.borrow_mut().cache,
    )?;
    let materials = options(vm, &mut shape, &mut style, &mut f, &faces, mode)?;
    if textured {
        let (panel, flow) = panels::collect(
            vm,
            body,
            &values,
            &mut style.style,
            &mut f,
            at,
            Some(shape.vertices.len()),
        )?;
        if !matches!(flow, Flow::Next) {
            return Ok(flow);
        }
        faces = panels::triangles(vm, &faces, &panel.uv, at)?;
        style.panel = Some(panel);
    }
    if kind == Kind::Point {
        let pos = f.pos("r", at);
        let radius = f.scalar("r", 2., at)?;
        if radius <= 0. {
            return Err(invalid(pos, "The r attribute of point must be positive"));
        }
        style.point_radius = radius;
        style
            .style
            .insert("r".into(), vm.svg_value(&Value::Num(radius), pos)?);
    }
    if kind == Kind::Text {
        if let Some(text) = body {
            style.label = vm.svg_value(text, at)?;
        }
    }
    if let Some(value) = f.pop("clipId") {
        let pos = f.pos("clipId", at);
        if faces.is_empty()
            || mode != "solid"
            || style.style.get("fill").is_some_and(|x| x == "none")
        {
            return Err(invalid(pos, "clipId requires a filled 3D primitive"));
        }
        let name = vm.svg_value(&value, pos)?;
        if name.is_empty() || name.starts_with('#') || name.chars().any(char::is_whitespace) {
            return Err(invalid(
                pos,
                "clipId must be a nonempty ID without whitespace or a leading #",
            ));
        }
        style.clip_id = Some(name);
    }
    f.reject(at)?;
    if mode != "solid" {
        style.style.insert("fill".into(), "none".into());
    }
    if matches!(kind, Kind::Line | Kind::Polyline)
        || (mesh && style.style.get("fill").is_some_and(|s| s == "none"))
    {
        style
            .style
            .entry("stroke".into())
            .or_insert_with(|| "currentColor".into());
    }
    if !style.style.get("stroke").is_some_and(|s| s != "none") && !shape.contours.hidden {
        shape.paths.clear();
    }
    let mut c = active.borrow_mut();
    let fill = style.style.get("fill").map_or("#000", String::as_str);
    if !faces.is_empty() && mode != "wireframe" && (mesh || fill != "none") {
        if let Some(opacity) = style.style.get("opacity") {
            if decimal(opacity, at)? != 1. {
                return Err(invalid(at, "3D occluding faces must be opaque"));
            }
        }
        faces::paint(vm, &mut c, &mut shape, faces, fill, materials)?;
    }
    c.scene.shapes.push(shape);
    c.drawings.push(Drawing {
        at,
        fields: origins,
        trace,
        placement,
        call_files,
    });
    c.styles.push(style);
    Ok(Flow::Next)
}
