//! Emit SVG layers in paint order, preserving independent styling and identity
//! for fills, hidden strokes, outlines and anchors.
use super::*;
use crate::binding::Host;
use crate::{
    svg::{Attrs, Node},
    vector::{Geometry, Verb},
    Result,
};
use std::sync::Arc;

fn channel<H: Host>(
    vm: &mut H,
    shape: &Shape,
    style: &ShapeStyle,
    paints: &[String],
    entry: &Entry,
) -> Result<Node> {
    let mut node = Node::new("path", shape.at);
    node.projected = true;
    node.attrs.clone_from(&style.style);
    node.attrs.shift_remove("id");
    node.calls.clone_from(&style.calls);
    let kind = entry.channel;
    let digits = vm.options().projection_digits as i32;
    let fmt = |x| paths::fmt(x, digits);
    if let Payload::Anchor([x, y]) = entry.payload {
        let (xkey, ykey) = if shape.kind == Kind::Point {
            node.name = "circle".into();
            node.projected_geometry = Some(Arc::new(Geometry::Circle(x, y, style.point_radius)));
            ("cx", "cy")
        } else {
            node.name = "text".into();
            let mut child = Node::new("!text", node.at);
            child.value = style.label.clone();
            node.children.push(child);
            ("x", "y")
        };
        node.attrs.insert(xkey.into(), fmt(x));
        node.attrs.insert(ykey.into(), fmt(y));
    } else if let Payload::Line(points) = entry.payload {
        node.name = "line".into();
        let [x1, y1, x2, y2] = points;
        node.projected_geometry = Some(Arc::new(Geometry::Path(Arc::new([
            Verb::Move(x1, y1),
            Verb::Line(x2, y2),
        ]))));
        for (k, v) in ["x1", "y1", "x2", "y2"].into_iter().zip(points) {
            node.attrs.insert(k.into(), fmt(v));
        }
    } else {
        if kind == "surface" {
            if let Some(id) = entry.paint {
                node.attrs.insert("fill".into(), paints[id].clone());
            }
            node.attrs.insert("stroke".into(), "none".into());
        } else {
            node.attrs.insert("fill".into(), "none".into());
            if kind == "hidden" {
                node.attrs.extend(style.hidden_style.clone());
            }
            if shape.kind == Kind::Mesh
                && shape.simple_stroke
                && node
                    .attrs
                    .get("stroke-linecap")
                    .is_some_and(|v| v == "round")
            {
                node.attrs
                    .entry("stroke-linejoin".into())
                    .or_insert_with(|| "round".into());
            }
        }
        node.projected_geometry = Some(Arc::new(match &entry.payload {
            Payload::Oval {
                center: [x, y],
                radii: [rx, ry],
                rotation,
            } => {
                node.attrs.insert("cx".into(), fmt(*x));
                node.attrs.insert("cy".into(), fmt(*y));
                if rx == ry && shape.kind == Kind::Circle {
                    node.name = "circle".into();
                    node.attrs.insert("r".into(), fmt(*rx));
                    Geometry::Circle(*x, *y, *rx)
                } else {
                    node.name = "ellipse".into();
                    if *rotation != 0. {
                        let transform = format!(
                            "rotate({} {} {})",
                            paths::fmt(*rotation, 6),
                            fmt(*x),
                            fmt(*y)
                        );
                        node.attrs.insert("transform".into(), transform);
                    }
                    node.attrs.insert("rx".into(), fmt(*rx));
                    node.attrs.insert("ry".into(), fmt(*ry));
                    Geometry::Ellipse(*x, *y, *rx, *ry)
                }
            }
            Payload::Path(path) => {
                let d = encoding::projected(vm, shape.at, path)?;
                node.attrs.insert("d".into(), d);
                Geometry::Path(path.verbs.clone())
            }
            Payload::Arc { data, verbs } => {
                if vm.options().optimization != 0 {
                    vm.budget()
                        .charge(shape.at, 1 + data.len() / 8, 96 + data.len() * 4)?;
                }
                node.attrs.insert("d".into(), data.to_string());
                Geometry::Path(verbs.clone())
            }
            _ => unreachable!(),
        }));
    }
    Ok(node)
}

fn geometry(k: &str) -> bool {
    matches!(k, "d" | "cx" | "cy" | "r" | "rx" | "ry" | "transform")
}

fn visible_clip(at: usize, id: &str, surfaces: &[Node]) -> Node {
    let mut clip = Node::new("clipPath", at);
    clip.attrs.insert("id".into(), id.into());
    for surface in surfaces {
        let mut part = Node::new(&surface.name, at);
        part.projected = true;
        part.projected_geometry = surface.projected_geometry.clone();
        for (k, v) in &surface.attrs {
            if geometry(k) {
                part.attrs.insert(k.clone(), v.clone());
            }
        }
        clip.children.push(part);
    }
    let mut defs = Node::new("defs", at);
    defs.children.push(clip);
    defs
}

fn shadow(at: usize, id: &str, path: shadows::Shadow) -> Node {
    let mut node = Node::new("path", at);
    node.projected = true;
    node.projected_geometry = Some(Arc::new(Geometry::Path(path.verbs.into())));
    node.attrs = Attrs::from([
        ("d".into(), path.data),
        ("fill".into(), "#000".into()),
        ("fill-opacity".into(), "0.25".into()),
        ("clip-path".into(), format!("url(#{id})")),
        ("stroke".into(), "none".into()),
        ("fill-rule".into(), "nonzero".into()),
    ]);
    node
}

fn account<H: Host>(
    vm: &mut H,
    node: &mut Node,
    file: usize,
    calls: &[(String, usize)],
) -> Result<()> {
    node.file = file;
    if node.calls.is_empty() {
        node.calls = calls.to_vec();
    }
    for value in node.attrs.values() {
        let n = value.encode_utf16().count();
        if n > vm.budget().limits.string {
            return Err(vm.budget().exceeded(node.at, "string", n));
        }
        vm.budget().charge(node.at, 1 + n / 64, 96)?;
    }
    // The root of each output is charged when the scene compiler pushes it.
    for child in &mut node.children {
        // The scene compiler already charged the live panel artwork.
        if child.name == "!panel-artwork" {
            continue;
        }
        vm.budget().node_count += 1;
        if vm.budget().node_count > vm.budget().limits.nodes {
            let budget = vm.budget();
            return Err(budget.exceeded(child.at, "nodes", budget.node_count));
        }
        vm.budget()
            .charge(child.at, 1, 320 + 8 * node.calls.len())?;
        account(vm, child, file, &node.calls)?;
    }
    Ok(())
}

fn paint_layer(channel: &str) -> usize {
    match channel {
        "surface" => 0,
        "hidden" => 1,
        "stroke" => 2,
        _ => 3,
    }
}

pub(crate) fn draw<H: Host>(
    vm: &mut H,
    scene: &Scene,
    styles: &[ShapeStyle],
    paints: &[String],
    lights: &[ShadowLight],
) -> Result<Vec<Node>> {
    let start = vm.options().profile3d.then(std::time::Instant::now);
    let frame = frames::project(vm, scene)?;
    let mut shadows = shadows::paths(
        vm.budget(),
        scene,
        styles.iter().map(|s| (s.shadow, s.receiver)),
        lights,
    )?;
    if let Some(start) = start {
        vm.timings().kernel += start.elapsed();
    }
    let mut entries = frame.entries.iter().peekable();
    let mut definitions = Vec::new();
    let mut layers: [Vec<Node>; 4] = Default::default();
    // CSS class names follow channel creation order, before the layer sort.
    let mut projection_order = vm.budget().node_count;
    for (index, (shape, style)) in scene.shapes.iter().zip(styles).enumerate() {
        let mut channels: [Vec<Node>; 4] = Default::default();
        let mut panels = Vec::new();
        // A clipped fill may disappear. Keep its place in the original
        // palette, independent of the other channels visible in this pose.
        let mut faces = std::collections::HashMap::new();
        for (i, (_, paint)) in shape.faces.iter().enumerate() {
            faces.entry(*paint).or_insert(i);
        }
        while let Some(entry) = entries.next_if(|e| e.shape == index) {
            if entry.channel == "stroke" && style.style.get("stroke").is_some_and(|v| v == "none") {
                continue;
            }
            let paint = entry.paint;
            let layer = paint_layer(entry.channel);
            let mut node = channel(vm, shape, style, paints, entry)?;
            node.series = Some((layer, index, faces.get(&paint).copied().unwrap_or(0)));
            node.projection_order = projection_order;
            projection_order += 1;
            if style.panel.is_some() && layer == 0 {
                panels.push((paint, node.clone()));
            }
            channels[layer].push(node);
        }
        let mut clip_id = style.clip_id.clone();
        let shadow_path = shadows.remove(&index);
        if shadow_path.is_some() && !channels[0].is_empty() && clip_id.is_none() {
            clip_id = Some(format!("__vela_plane_{}_shadow", vm.state().serial));
            vm.state_mut().serial += 1;
        }
        if let Some(id) = &clip_id {
            let mut defs = visible_clip(shape.at, id, &channels[0]);
            defs.trace = vec![index];
            account(vm, &mut defs, style.file, &style.calls)?;
            definitions.push(defs);
        }
        if let Some(panel) = &style.panel {
            let panel_id = vm.state().serial;
            if !panel.content.is_empty() {
                vm.state_mut().serial += 1;
            }
            channels[0] =
                crate::space3d::scene::panel_nodes(vm, scene, index, panel, panels, panel_id)?;
        }
        if let (Some(path), Some(id)) = (shadow_path, clip_id) {
            if !channels[0].is_empty() {
                let mut node = shadow(shape.at, &id, path);
                node.projection_order = projection_order;
                projection_order += 1;
                channels[0].push(node);
            }
        }
        if let Some(id) = style.style.get("id") {
            let primary = channels
                .iter()
                .position(|layer| !layer.is_empty())
                .unwrap_or(0);
            let mut group = Node::new("g", shape.at);
            group.attrs.insert("id".into(), id.clone());
            group.children = std::mem::take(&mut channels[primary]);
            channels[primary].push(group);
        }
        for (nodes, layer) in channels.into_iter().zip(&mut layers) {
            for mut node in nodes {
                // Collection replaces this temporary source index with the live
                // expansion trace, including on projection cache hits.
                node.trace = vec![index];
                account(vm, &mut node, style.file, &style.calls)?;
                layer.push(node);
            }
        }
    }
    definitions.extend(layers.into_iter().flatten());
    Ok(definitions)
}
