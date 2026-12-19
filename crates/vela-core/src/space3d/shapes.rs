//! Resolve group inheritance, bind each primitive's positional and named
//! fields and snapshot the SVG styles before any subsequent VM statement.

use super::materials::Material;
use super::*;
use crate::render::{Kind, Motion, Shape, Strip};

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

fn style_value(vm: &mut Vm, kind: &str, name: &str, value: &Value, at: usize) -> Result<String> {
    if name == "stroke-dasharray" {
        if let Value::Array(data) = value {
            let text = crate::svg::array_value(kind, name, &data.borrow(), at)?;
            return vm.svg_value(&Value::Str(text), at);
        }
    }
    vm.svg_value(value, at)
}

fn group_indices(vm: &mut Vm, mut value: Value, count: usize, at: usize) -> Result<Strip> {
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
        vm.charge(at, count, 32 * count)?;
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

fn lines(
    vm: &mut Vm,
    shape: &mut Shape,
    style: &mut ShapeStyle,
    f: &mut Fields,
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

fn flag(value: Option<Value>, at: usize) -> Result<bool> {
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

fn options(
    vm: &mut Vm,
    shape: &mut Shape,
    style: &mut ShapeStyle,
    f: &mut Fields,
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
        vm.charge(at, 4 * rows.len(), 256 * rows.len())?;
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
        vm.charge(at, n, 8 * n)?;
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

impl Vm {
    pub(crate) fn space_element(
        &mut self,
        name: &str,
        fields: &[Field],
        body: Option<&Block>,
        env: &Env,
        at: usize,
    ) -> Result<Flow> {
        let active = self
            .space
            .active
            .clone()
            .ok_or_else(|| invalid(at, "Expected an active 3D scene"))?;
        let mut scope = active.borrow().scope.clone();
        if scope.text.is_some() {
            return Err(invalid(
                at,
                "3D text accepts only !text and computation statements",
            ));
        }
        let (kind, sig) = signature(name, at)?;
        let mut f = Fields::default();
        let keys = sig.split_whitespace().collect::<Vec<_>>();
        let mut origins = crate::svg::field_origins(fields, &keys);
        origins.retain(|_, v| v.kind == "positional");
        // Check scalar SVG values at insertion time even if overridden.
        // Validate the final captured dash array when binding the style.
        let mut paint = IndexMap::new();
        for field in fields {
            for (k, v, pos) in
                self.collect_fields(std::slice::from_ref(field), env, &mut origins)?
            {
                let Some(k) = k else {
                    f.args.push(v);
                    continue;
                };
                if PAINT.contains(&k.as_str()) {
                    let v = if k == "stroke-dasharray" && matches!(v, Value::Array(_)) {
                        v
                    } else {
                        Value::Str(self.svg_value(&v, pos)?)
                    };
                    paint.insert(k, (v, pos));
                } else {
                    f.put(&k, v, key_offset(std::slice::from_ref(field), &k, pos));
                }
            }
        }
        for (k, (v, pos)) in paint {
            let text = if let Value::Str(text) = v {
                text
            } else {
                style_value(self, name, &k, &v, pos)?
            };
            scope.style.insert(k, text);
        }
        active.borrow_mut().started = true;
        self.charge(at, 1, 384)?;
        let mut values = f.bind(name, sig, None, at)?;
        scope.local = Rc::new(vec![IDENTITY]);
        if let Some(value) = f.pop("transform") {
            transform::transforms(self, &active, &mut scope, value, f.pos("transform", at))?;
        }
        if name == "g" {
            f.reject(at)?;
            let body = body
                .filter(|_| !scope.style.contains_key("id"))
                .ok_or_else(|| {
                    invalid(
                        at,
                        "A 3D g requires a child block. Place id on an individual primitive",
                    )
                })?;
            let previous = {
                let mut c = active.borrow_mut();
                c.next_scope += 1;
                scope.scopes.push(c.next_scope);
                scope.group = true;
                if scope.track.is_some() && scope.motion_group.is_none() {
                    scope.motion_group = Some(c.next_scope);
                    scope.parent_track = scope.track;
                }
                std::mem::replace(&mut c.scope, scope)
            };
            let flow = self.execute(body, env, true);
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
                "A mesh texture requires mode=solid, uv and a 2D SVG child block",
            ));
        }
        if mesh {
            for (value, key) in values.iter_mut().zip(["vertices", "faces"]) {
                unpack(self, key, value, f.pos(key, at))?;
            }
            for k in ["edges", "uv"] {
                let pos = f.pos(k, at);
                if let Some(value) = f.attrs.get_mut(k) {
                    unpack(self, k, value, pos)?;
                }
            }
        }
        let mut style = ShapeStyle {
            file: self.file,
            kind: name.into(),
            style: scope.style.clone(),
            motion_group: scope.motion_group,
            parent_track: scope.parent_track,
            scopes: scope.scopes.clone(),
            calls: self.stack.clone(),
            ..Default::default()
        };
        let mut shape = Shape {
            at,
            kind,
            ..Default::default()
        };
        if name == "plane" {
            let (panel, flow) =
                panels::collect(self, env, body, &values, &mut style.style, &mut f, at, None)?;
            if !matches!(flow, Flow::Next) {
                return Ok(flow);
            }
            style.panel = Some(panel);
        }
        let attr = |k: &str, default: &str| {
            style
                .style
                .get(k)
                .or_else(|| self.canvas.get(k))
                .is_none_or(|x| x == default)
        };
        shape.simple_stroke = !self.canvas.contains_key("class")
            && !self.canvas.contains_key("style")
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

        // Animated geometry stays in local coordinates. Apply absolute poses
        // at each sample to avoid accumulating roundoff across the track.
        let matrix = if scope.track.is_some() {
            IDENTITY
        } else {
            scope.world[0]
        };
        let mut faces = mesh::geometry(
            self,
            &mut shape,
            &values,
            &mut f,
            &matrix,
            &mut active.borrow_mut().cache,
        )?;
        let materials = options(self, &mut shape, &mut style, &mut f, &faces, mode)?;
        if textured {
            let (panel, flow) = panels::collect(
                self,
                env,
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
            faces = panels::triangles(self, &faces, &panel.uv, at)?;
            style.panel = Some(panel);
        }
        if kind == Kind::Point {
            let pos = f.pos("r", at);
            let radius = f.scalar("r", 2., at)?;
            if radius <= 0. {
                return Err(invalid(pos, "The r attribute of point must be positive"));
            }
            style
                .style
                .insert("r".into(), self.svg_value(&Value::Num(radius), pos)?);
        }
        if kind == Kind::Text {
            if let Some(body) = body {
                scope.text = Some(String::new());
                let previous = std::mem::replace(&mut active.borrow_mut().scope, scope.clone());
                let flow = self.execute(body, env, true);
                style.label = std::mem::replace(&mut active.borrow_mut().scope, previous)
                    .text
                    .unwrap_or_default();
                let flow = flow?;
                if !matches!(flow, Flow::Next) {
                    return Ok(flow);
                }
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
            let name = self.svg_value(&value, pos)?;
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
            faces::paint(
                self,
                &mut c,
                &mut shape,
                faces,
                fill,
                materials,
                scope.track,
            )?;
        }
        if let Some(track) = scope.track {
            let index = c.scene.shapes.len();
            shape.motion = Some(c.scene.motions.len());
            c.scene.motions.push(Motion {
                shape: index,
                track,
            });
        }
        c.scene.shapes.push(shape);
        c.drawings.push(Drawing {
            fields: origins,
            trace: self
                .scope_ids
                .iter()
                .filter_map(|s| s["id"].as_u64().map(|id| id as usize))
                .collect(),
            call_files: self.call_files.clone(),
        });
        c.styles.push(style);
        Ok(Flow::Next)
    }
}
