//! Project a reusable SVG subtree onto a plane or a UV mesh. Perspective
//! artwork is a fan of clipped vector instances sharing one source definition.

use super::*;
use crate::render::{dot, lerp, norm, Paint, Strip, View};

type Uv = [f64; 2];
type Triangle = [Vertex; 3];
type Patch = [Uv; 3];

#[derive(Debug, Clone)]
pub(crate) struct Panel {
    pub content: Vec<Node>,
    pub bounds: Bounds,
    pub tolerance: f64,
    pub uv: Vec<Uv>,
}

fn uv_points(
    vm: &mut Vm,
    value: Value,
    count: usize,
    [x, y, w, h]: Bounds,
    at: usize,
) -> Result<Vec<Uv>> {
    let value = if let Value::Str(s) = value {
        let n = s.chars().count();
        vm.charge(at, n, 32 * n)?;
        Value::array(
            split_xyz(&s)
                .iter()
                .map(|s| Value::Str((*s).into()))
                .collect(),
        )
    } else {
        value
    };
    vm.charge(at, 2 * count, 160 * count)?;
    let mismatch = || invalid(at, "mesh uv requires one coordinate pair per vertex");
    let Value::Array(data) = value else {
        return Err(mismatch());
    };
    let data = data.borrow();
    let flat = !matches!(data.first(), Some(Value::Array(_)));
    if data.len() != if flat { 2 * count } else { count } {
        return Err(mismatch());
    }
    let mut result = Vec::with_capacity(count);
    for i in 0..count {
        let [u, v] = if flat {
            numbers(&data[2 * i..2 * i + 2], at)?
        } else {
            vector(&data[i], at)?
        };
        if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
            return Err(invalid(
                at,
                format!("mesh uv[{i}] coordinates must be in [0,1]"),
            ));
        }
        result.push([x + w * u, y + h * v]);
    }
    Ok(result)
}

pub(super) fn collect(
    vm: &mut Vm,
    env: &Env,
    body: Option<&Block>,
    values: &[Value],
    style: &mut Attrs,
    f: &mut Fields,
    at: usize,
    count: Option<usize>,
) -> Result<(Panel, Flow)> {
    let body = body.ok_or_else(|| invalid(at, "plane requires a 2D SVG child block"))?;
    let (kind, [w, h]) = if count.is_some() {
        ("mesh", [1., 1.])
    } else {
        ("plane", numbers(&values[3..], at)?)
    };
    let bounds = f
        .pop("viewBox")
        .map_or(Ok([0., 0., w, h]), |v| vector(&v, at))?;
    let tolerance = f.scalar("tolerance", 0.75, at)?;
    if w.min(h).min(bounds[2]).min(bounds[3]).min(tolerance) <= 0. {
        return Err(invalid(
            at,
            format!("{kind} width, height, viewBox dimensions and tolerance must be positive"),
        ));
    }
    if bounds[0] + bounds[2] == bounds[0] || bounds[1] + bounds[3] == bounds[1] {
        return Err(invalid(
            at,
            format!("{kind} viewBox exceeds floating-point precision"),
        ));
    }
    if style.entry("fill".into()).or_insert_with(|| "#fff".into()) == "none" {
        return Err(invalid(
            at,
            format!("A {kind} texture requires an opaque background"),
        ));
    }
    let uv = match count {
        Some(n) => uv_points(vm, f.pop("uv").unwrap_or_default(), n, bounds, at)?,
        None => vec![],
    };

    // The artwork's children execute once, in an isolated 2D drawing scope.
    vm.space.panel = vm.space.active.take();
    let saved = std::mem::take(&mut vm.nodes);
    let mut ns = vm.actual_ns.last().cloned().unwrap_or_default();
    ns.insert(String::new(), crate::svg::SVG.into());
    vm.actual_ns.push(ns);
    // The texture has a private 2D transform chain. Keep the enclosing
    // canvas and camera available for getCTM() and camera.project().
    let parents = std::mem::replace(&mut vm.parents, vec![Node::new("g", at)]);
    let preceding = std::mem::replace(&mut vm.preceding, vec![vec![]]);
    let result = vm.execute(body, env, true);
    vm.parents = parents;
    vm.preceding = preceding;
    vm.actual_ns.pop();
    let content = std::mem::replace(&mut vm.nodes, saved);
    vm.space.active = vm.space.panel.take();
    Ok((
        Panel {
            content,
            bounds,
            tolerance,
            uv,
        },
        result?,
    ))
}

pub(super) fn triangles(vm: &mut Vm, faces: &[Strip], uv: &[Uv], at: usize) -> Result<Vec<Strip>> {
    let mut result = Vec::new();
    for face in faces {
        for i in 1..face.len() - 1 {
            vm.charge(at, 3, 224)?;
            let tri = [face[0], face[i], face[i + 1]];
            let [[x, y], [a, b], [c, d]] = tri.map(|j| uv[j]);
            if (a - x) * (d - y) == (b - y) * (c - x) {
                return Err(invalid(at,format!("mesh uv triangle ({}, {}, {}) is degenerate. Check the coordinates and viewBox",tri[0],tri[1],tri[2])));
            }
            result.push(tri.to_vec());
        }
    }
    Ok(result)
}

// SVG panel coordinates use thirteen significant digits. Round the mantissa
// first so a carry across a power of ten also selects the correct notation.
fn num(x: f64) -> String {
    if x == 0. {
        return "0".into();
    }
    let s = format!("{:.12e}", x.abs());
    let (mantissa, exp) = s.split_once('e').unwrap();
    let exp = exp.parse::<i32>().unwrap();
    let mut out = if x < 0. { "-".into() } else { String::new() };
    if !(-4..13).contains(&exp) {
        out.push_str(mantissa.trim_end_matches('0').trim_end_matches('.'));
        out.push_str(&format!("e{exp:+03}"));
        return out;
    }
    let digits = mantissa.replace('.', "");
    let digits = digits.trim_end_matches('0');
    if exp < 0 {
        out.push_str("0.");
        out.push_str(&"0".repeat((-exp - 1) as usize));
        out.push_str(digits);
    } else {
        let n = exp as usize + 1;
        if n >= digits.len() {
            out.push_str(digits);
            out.push_str(&"0".repeat(n - digits.len()));
        } else {
            out.push_str(&digits[..n]);
            out.push('.');
            out.push_str(&digits[n..]);
        }
    }
    out
}

#[derive(Clone, Copy)]
struct Vertex {
    point: V3,
    uv: Uv,
    screen: V3,
}

impl Vertex {
    fn project(&mut self, view: &View) -> Result<()> {
        self.screen = view
            .project(self.point)
            .map_err(|e| invalid(e.at, e.message))?;
        Ok(())
    }
}

fn affine(tri: Triangle, at: usize) -> Result<Option<String>> {
    let [u, v] = tri[0].uv;
    let [p, q, r] = tri.map(|v| v.screen);
    let du = tri[1].uv[0] - u;
    let dv = tri[1].uv[1] - v;
    let eu = tri[2].uv[0] - u;
    let ev = tri[2].uv[1] - v;
    let det = du * ev - dv * eu;
    if det == 0. {
        return Ok(None);
    }
    let a = ((q[0] - p[0]) * ev - (r[0] - p[0]) * dv) / det;
    let b = ((q[1] - p[1]) * ev - (r[1] - p[1]) * dv) / det;
    let c = ((r[0] - p[0]) * du - (q[0] - p[0]) * eu) / det;
    let d = ((r[1] - p[1]) * du - (q[1] - p[1]) * eu) / det;
    let coeff = [a, b, c, d, p[0] - a * u - c * v, p[1] - b * u - d * v];
    if !coeff.iter().all(|x| x.is_finite()) {
        return Err(invalid(at, "Texture projection matrix is out of range"));
    }
    Ok(Some(format!("matrix({})", coeff.map(num).join(" "))))
}

fn clip(poly: &mut Vec<Vertex>, view: &View) {
    // Carry source UVs through the clipping planes before perspective division.
    let mut next = Vec::new();
    for &(normal, offset) in &view.planes {
        let Some(mut a) = poly.last().copied() else {
            return;
        };
        let mut da = dot(normal, a.point) + offset;
        next.clear();
        for &b in poly.iter() {
            let db = dot(normal, b.point) + offset;
            if da < 0. && db > 0. || db < 0. && da > 0. {
                let t = da / (da - db);
                next.push(Vertex {
                    point: lerp(a.point, b.point, t),
                    uv: std::array::from_fn(|i| a.uv[i] + (b.uv[i] - a.uv[i]) * t),
                    screen: [0.; 3],
                });
            }
            if db >= 0. {
                next.push(b);
            }
            a = b;
            da = db;
        }
        std::mem::swap(poly, &mut next);
    }
}

fn tiles(
    vm: &mut Vm,
    at: usize,
    view: &View,
    matrix: Option<Matrix>,
    corners: &[(V3, Uv)],
    tolerance: f64,
    mut stamp: impl FnMut(String, Option<Patch>) -> Result<()>,
) -> Result<()> {
    let mut poly = Vec::new();
    for &(p, uv) in corners {
        let point = if let Some(m) = &matrix {
            transform::transform_point(at, m, p)?
        } else {
            p
        };
        poly.push(Vertex {
            point: view.local(point),
            uv,
            screen: [0.; 3],
        });
    }
    if view.lens.ortho || poly.iter().all(|p| p.point[2] == poly[0].point[2]) {
        let mut tri = [poly[0], poly[1], poly[2]];
        for p in &mut tri {
            if view.lens.ortho {
                p.point[2] = 1.;
            }
            p.project(view)?;
        }
        return stamp(
            affine(tri, at)?
                .ok_or_else(|| invalid(at, "Texture viewBox exceeds floating-point precision"))?,
            None,
        );
    }
    clip(&mut poly, view);
    for p in &mut poly {
        p.project(view)?;
    }
    let mut work: Vec<_> = poly
        .windows(2)
        .skip(1)
        .map(|pair| [poly[0], pair[0], pair[1]])
        .collect();
    while let Some(tri) = work.pop() {
        vm.charge(at, 12, 512)?;
        let mut edge = 0;
        let mut worst = 0.;
        let mut depth = tri[0].point[2];
        // The sum of pairwise products of barycentric weights is at most
        // one third. Split the first worst edge until the bound is met.
        for i in 0..3 {
            let (a, b) = (tri[i], tri[(i + 1) % 3]);
            let dist = norm(a.screen[0] - b.screen[0], a.screen[1] - b.screen[1], 0.);
            let error = (a.point[2] - b.point[2]).abs() * dist;
            if error > worst {
                edge = i;
                worst = error;
            }
            depth = depth.min(a.point[2]);
        }
        if worst <= 3. * tolerance * depth {
            if let Some(matrix) = affine(tri, at)? {
                stamp(matrix, Some(tri.map(|v| v.uv)))?;
            }
            continue;
        }
        let a = tri[edge];
        let b = tri[(edge + 1) % 3];
        let c = tri[(edge + 2) % 3];
        let uv = std::array::from_fn(|i| (a.uv[i] + b.uv[i]) * 0.5);
        let mut mid = Vertex {
            point: lerp(a.point, b.point, 0.5),
            uv,
            screen: [0.; 3],
        };
        mid.project(view)?;
        if uv == a.uv || uv == b.uv {
            return Err(invalid(
                at,
                "Texture subdivision exceeds floating-point precision. Increase tolerance",
            ));
        }
        work.push([mid, b, c]);
        work.push([a, mid, c]);
    }
    Ok(())
}

fn node<const N: usize>(
    name: &str,
    at: usize,
    attrs: [(&str, String); N],
    children: Vec<Node>,
) -> Node {
    let mut node = Node::new(name, at);
    node.attrs
        .extend(attrs.into_iter().map(|(k, v)| (k.into(), v)));
    node.children = children;
    node
}

type Pose = (Camera, Lens, Option<Matrix>);

fn pose_groups(scene: &Scene, index: usize, visible: &[bool]) -> Vec<(Pose, Vec<usize>)> {
    let motion = scene.shapes[index].motion.map(|i| scene.motions[i].track);
    let mut poses: Vec<(Pose, Vec<usize>)> = Vec::new();
    for (i, &show) in visible.iter().enumerate() {
        if !show {
            continue;
        }
        let mut camera = scene.cameras.get(i).copied().unwrap_or(scene.camera);
        let lens = scene.lenses.get(i).copied().unwrap_or(scene.lens);
        if i != 0 {
            if let Some(clock) = scene.orbit.as_ref().filter(|o| o.angle != 0.) {
                camera = render::orbit(&camera, clock.rotations[i - 1]);
            }
        }
        let key = (camera, lens, motion.map(|j| scene.transforms[j][i]));
        if let Some((_, frames)) = poses.iter_mut().find(|(p, _)| *p == key) {
            frames.push(i);
        } else {
            poses.push((key, vec![i]));
        }
    }
    if poses.is_empty() {
        // A static patch can be revealed only between two authored samples.
        poses.push(((scene.camera, scene.lens, None), vec![0]));
    }
    poses
}

fn triggered(
    at: usize,
    clock: &Orbit,
    steps: &[usize],
    mut children: Vec<Node>,
    optimized: bool,
) -> Node {
    let mut switches = IndexMap::from([(0, "none")]);
    for &step in steps {
        switches.insert(step, "inline");
        if step < clock.samples {
            switches.insert(step + 1, "none");
        }
    }
    let mut times = Vec::new();
    let mut states = Vec::new();
    for (i, mode) in switches {
        if states.last() != Some(&mode) {
            times.push(clock.stamp(i));
            states.push(mode);
        }
    }
    let mut trigger = node("animate", at, [("attributeName", "display".into())], vec![]);
    trigger.attrs.extend(clock.attributes(optimized));
    trigger.attrs.insert("calcMode".into(), "discrete".into());
    trigger.attrs.insert("keyTimes".into(), times.join(";"));
    trigger.attrs.insert("values".into(), states.join(";"));
    children.insert(0, trigger);
    node("g", at, [("display", states[0].into())], children)
}

pub(crate) fn panel_nodes(
    vm: &mut Vm,
    scene: &Scene,
    index: usize,
    panel: &Panel,
    surfaces: Vec<(Paint, Node, Vec<bool>)>,
    clock: Option<&Orbit>,
    panel_id: usize,
) -> Result<Vec<Node>> {
    if panel.content.is_empty() {
        return Ok(surfaces.into_iter().map(|(_, node, _)| node).collect());
    }
    let shape = &scene.shapes[index];
    let at = shape.at;
    let prefix = format!("__vela_plane_{panel_id}_");
    let source = format!("{prefix}content");
    let mut defs = vec![node(
        "g",
        at,
        [("id", source.clone())],
        panel.content.clone(),
    )];
    let mesh = !panel.uv.is_empty();
    let mut faces = HashMap::new();
    if mesh {
        vm.charge(at, shape.faces.len(), 96 * shape.faces.len())?;
        for (indices, paint) in &shape.faces {
            faces.insert(*paint, indices);
        }
    }
    let mut output = Vec::new();
    for (i, (paint, mut surface, visible)) in surfaces.into_iter().enumerate() {
        let [x, y, w, h] = panel.bounds;
        let (name, corners): (String, Vec<_>) = if mesh {
            (
                format!("{prefix}{i}_"),
                faces[&paint]
                    .iter()
                    .map(|&k| (shape.vertices[k], panel.uv[k]))
                    .collect(),
            )
        } else {
            (
                prefix.clone(),
                [3, 2, 1, 0]
                    .into_iter()
                    .zip([[x, y], [x + w, y], [x + w, y + h], [x, y + h]])
                    .map(|(k, uv)| (shape.vertices[k], uv))
                    .collect(),
            )
        };
        let base = format!("{name}face");
        surface.attrs.insert("id".into(), base.clone());
        let mask = format!("{name}clip");
        let reference = node("use", at, [("href", format!("#{base}"))], vec![]);
        let crop = if mesh && shape.faces.len() > 1 {
            surface
                .attrs
                .insert("shape-rendering".into(), "crispEdges".into());
            defs.push(node(
                "mask",
                at,
                [("id", mask.clone()), ("mask-type", "alpha".into())],
                vec![reference],
            ));
            "mask"
        } else {
            defs.push(node(
                "clipPath",
                at,
                [("id", mask.clone())],
                vec![reference],
            ));
            "clip-path"
        };
        let mut cache = HashMap::new();
        let start = defs.len();
        let mut contents = Vec::new();
        let poses = pose_groups(scene, index, &visible);
        let moving = poses.len() > 1;
        for ((camera, lens, m), steps) in poses {
            let view =
                View::new(camera, lens, scene.viewport).map_err(|e| invalid(e.at, e.message))?;
            let mut parts = Vec::new();
            let max_nodes = vm.limits.nodes.saturating_sub(vm.node_count);
            let too_many = vm.exceeded(at, "nodes", vm.limits.nodes.saturating_add(1));
            tiles(vm, at, &view, m, &corners, panel.tolerance, |matrix, uv| {
                if parts.len() + contents.len() + defs.len() > max_nodes {
                    return Err(too_many.clone());
                }
                let target = if mesh && uv.is_some() {
                    format!("{name}backed")
                } else {
                    source.clone()
                };
                let mut stamp = node(
                    "use",
                    at,
                    [("href", format!("#{target}")), ("transform", matrix)],
                    vec![],
                );
                if let Some(uv) = uv {
                    let key = uv.map(|p| p.map(|x| if x == 0. { 0 } else { x.to_bits() }));
                    let id = cache.entry(key).or_insert_with(|| {
                        let id = format!("{name}{}", defs.len() - start);
                        let center: Uv =
                            std::array::from_fn(|i| uv.iter().map(|p| p[i]).sum::<f64>() / 3.);
                        let points = uv.map(|p| {
                            let xy: [String; 2] =
                                std::array::from_fn(|j| num(p[j] + (p[j] - center[j]) * 0.15));
                            xy.join(" ")
                        });
                        let path = node(
                            "path",
                            at,
                            [("d", format!("M{}Z", points.join("L")))],
                            vec![],
                        );
                        defs.push(node("clipPath", at, [("id", id.clone())], vec![path]));
                        id
                    });
                    stamp.attrs.insert("opacity".into(), ".99999994".into());
                    stamp
                        .attrs
                        .insert("clip-path".into(), format!("url(#{id})"));
                }
                parts.push(stamp);
                Ok(())
            })
            .map_err(|mut e| {
                e.frame = Some(steps[0]);
                e
            })?;
            if moving {
                contents.push(triggered(
                    at,
                    clock.unwrap(),
                    &steps,
                    parts,
                    vm.options.optimization != 0,
                ));
            } else {
                contents.extend(parts);
            }
        }
        if !cache.is_empty() {
            let mut backing = Node::new("rect", at);
            for (key, v) in ["x", "y", "width", "height"].into_iter().zip(panel.bounds) {
                backing.attrs.insert(key.into(), num(v));
            }
            backing.attrs.insert("stroke".into(), "none".into());
            backing.attrs.insert(
                "fill".into(),
                surface.attrs.get("fill").cloned().unwrap_or_default(),
            );
            backing.children.extend(
                surface
                    .children
                    .iter()
                    .filter(|n| n.attrs.get("attributeName").is_some_and(|s| s == "fill"))
                    .cloned(),
            );
            if mesh {
                let art = node("use", at, [("href", format!("#{source}"))], vec![]);
                defs.push(node(
                    "g",
                    at,
                    [("id", format!("{name}backed"))],
                    vec![backing, art],
                ));
            } else {
                defs[0].children.insert(0, backing);
            }
        }
        output.push(surface);
        output.push(node("g", at, [(crop, format!("url(#{mask})"))], contents));
    }
    output.insert(0, node("defs", at, [], defs));
    Ok(output)
}
