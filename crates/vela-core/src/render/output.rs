//! Emit SVG layers in paint order, preserving independent styling and identity
//! for fills, hidden strokes, outlines and anchors.
use super::{interpolation::compatible, schedule::Track, *};
use crate::{Attrs, Node, Result, Vm};

mod groups;

fn path_motion(
    vm: &mut Vm,
    at: usize,
    clock: &Clock,
    values: Vec<String>,
) -> Result<(Clock, Vec<String>, bool)> {
    vm.charge(
        at,
        values.len() + values.iter().map(String::len).sum::<usize>() / 8,
        32 * values.len(),
    )?;
    let mut cuts = vec![false; values.len()];
    let mut moving = false;
    for (i, pair) in values.windows(2).enumerate() {
        if pair[0] == pair[1] {
            continue;
        }
        if !compatible(&pair[0], &pair[1]) {
            cuts[i + 1] = true;
        } else if clock.time(i + 1) > clock.time(i) {
            moving = true;
        }
    }
    if !cuts.contains(&true) {
        return Ok((clock.clone(), values, true));
    }
    if !moving {
        return Ok((clock.clone(), values, false));
    }
    // Duplicate the previous pose at every unsafe boundary. A repeated time
    // holds the old contour until the exact instant that the new one appears.
    let mut times = Vec::new();
    let mut samples: Vec<String> = Vec::new();
    for (i, value) in values.into_iter().enumerate() {
        let time = clock.time(i);
        if cuts[i] && times[times.len() - 1] < time {
            times.push(time);
            samples.push(samples[samples.len() - 1].clone());
        }
        times.push(time);
        samples.push(value);
    }
    Ok((clock.expanded(times), samples, true))
}

fn join(vm: &mut Vm, at: usize, values: &[String]) -> Result<String> {
    let size = values.iter().map(String::len).sum::<usize>() + values.len().saturating_sub(1);
    vm.charge(at, 1 + size / 64, 4 * size)?;
    if size > vm.limits.string {
        return Err(vm.exceeded(at, "string", size));
    }
    Ok(values.join(";"))
}

fn animation(
    vm: &mut Vm,
    at: usize,
    clock: &Clock,
    attr: &str,
    values: Vec<String>,
    linear: bool,
) -> Result<Node> {
    let optimized = vm.options.optimization != 0;
    let mut node = Node::new("animate", at);
    node.attrs.insert("attributeName".into(), attr.into());
    node.attrs.extend(clock.attributes(optimized));
    let (values, times, discrete) = if optimized {
        let encoded = encoding::optimize(vm, at, attr, clock, values, linear)?;
        (encoded.values, encoded.times, encoded.discrete)
    } else {
        let times = if !linear || !clock.times.is_empty() {
            Some(
                (0..=clock.samples)
                    .map(|i| clock.stamp(i))
                    .collect::<Vec<_>>(),
            )
        } else {
            None
        };
        (values, times, !linear)
    };
    finish_animation(vm, node, &values, times, discrete)
}

fn finish_animation(
    vm: &mut Vm,
    mut node: Node,
    values: &[String],
    times: Option<Vec<String>>,
    discrete: bool,
) -> Result<Node> {
    let at = node.at;
    node.attrs.insert("values".into(), join(vm, at, values)?);
    if discrete {
        node.attrs.insert("calcMode".into(), "discrete".into());
    }
    if let Some(times) = times {
        node.attrs.insert("keyTimes".into(), join(vm, at, &times)?);
    }
    Ok(node)
}

fn put_track(
    vm: &mut Vm,
    node: &mut Node,
    track: &Track,
    clock: Option<&Clock>,
    attr: &str,
    values: Vec<String>,
) -> Result<()> {
    let Some(first) = values.first() else {
        return Ok(());
    };
    node.attrs.insert(attr.into(), first.clone());
    if values.iter().all(|v| v == first) {
        return Ok(());
    }
    let timing = if attr == "fill" {
        clock
    } else {
        track.clock.as_ref()
    };
    let Some(timing) = timing else { return Ok(()) };
    let linear = track.linear && attr != "display";
    let child = if attr == "d" && linear && !track.shared {
        let (clock, values, linear) = path_motion(vm, node.at, timing, values)?;
        animation(vm, node.at, &clock, attr, values, linear)?
    } else {
        animation(vm, node.at, timing, attr, values, linear)?
    };
    node.children.push(child);
    Ok(())
}

fn anchor(vm: &mut Vm, node: &mut Node, point: bool, label: &str, track: &Track) -> Result<()> {
    if point {
        node.name = "circle".into();
    } else {
        node.name = "text".into();
        let mut child = Node::new("!text", node.at);
        child.value = label.to_string();
        node.children.push(child);
    }
    if track.values.iter().any(Option::is_none) {
        let values = track
            .values
            .iter()
            .map(|p| {
                if p.is_some() {
                    "inline".into()
                } else {
                    "none".into()
                }
            })
            .collect();
        put_track(vm, node, track, None, "display", values)?;
    }
    for (i, key) in (if point { ["cx", "cy"] } else { ["x", "y"] })
        .into_iter()
        .enumerate()
    {
        let mut last = track.values.iter().find_map(|p| match p {
            Some(Payload::Anchor(x, y)) => Some(if i == 0 { x } else { y }),
            _ => None,
        });
        let mut series = Vec::with_capacity(track.values.len());
        for value in &track.values {
            if let Some(Payload::Anchor(x, y)) = value {
                last = Some(if i == 0 { x } else { y });
            }
            series.push(last.cloned().unwrap_or_default());
        }
        put_track(vm, node, track, None, key, series)?;
    }
    Ok(())
}

// A transform would also move user-space paints, masks, filters and clips.
// Only factor geometry for plain channels whose appearance moves with it.
fn plain_mesh(style: &ShapeStyle, node: &Node) -> bool {
    style.panel.is_none()
        && !style.receiver
        && style.clip_id.is_none()
        && node.attrs.iter().all(|(k, v)| {
            matches!(
                k.as_str(),
                "d" | "fill"
                    | "stroke"
                    | "stroke-width"
                    | "stroke-linecap"
                    | "stroke-linejoin"
                    | "opacity"
                    | "fill-opacity"
                    | "stroke-opacity"
                    | "fill-rule"
            ) && !v.contains('(')
        })
}

fn mesh_motion(vm: &mut Vm, node: &mut Node, clock: &Clock, values: &[String]) -> Result<()> {
    node.attrs.insert("d".into(), values[0].clone());
    let (path, motion) = encoding::discrete_mesh(vm, node.at, clock, values)?;
    for (tag, attr, series) in [
        ("animate", "d", path),
        ("animateTransform", "transform", motion),
    ] {
        let Some(series) = series else { continue };
        node.children.push(series_node(
            vm,
            node.at,
            tag,
            attr,
            series,
            &clock.attributes(true),
        )?);
    }
    Ok(())
}

fn series_node(
    vm: &mut Vm,
    at: usize,
    tag: &str,
    attr: &str,
    series: encoding::Encoded,
    timing: &Attrs,
) -> Result<Node> {
    let mut child = Node::new(tag, at);
    child.attrs.insert("attributeName".into(), attr.into());
    if attr == "transform" {
        child.attrs.insert("type".into(), "translate".into());
    }
    child.attrs.extend(timing.clone());
    finish_animation(vm, child, &series.values, series.times, series.discrete)
}

fn channel(
    vm: &mut Vm,
    shape: &Shape,
    style: &ShapeStyle,
    paints: &[Vec<String>],
    clock: Option<&Clock>,
    track: &Track,
) -> Result<Node> {
    let mut node = Node::new("path", shape.at);
    node.projected = true;
    node.attrs.clone_from(&style.style);
    node.attrs.shift_remove("id");
    node.calls.clone_from(&style.calls);
    let kind = track.key.channel;
    if kind == "anchor" {
        anchor(
            vm,
            &mut node,
            shape.kind == Kind::Point,
            &style.label,
            track,
        )?;
    } else if let Some(Payload::Line(a, b)) = &track.values[0] {
        node.name = "line".into();
        for (k, v) in ["x1", "y1", "x2", "y2"]
            .into_iter()
            .zip(a.split_whitespace().chain(b.split_whitespace()))
        {
            node.attrs.insert(k.into(), v.into());
        }
    } else {
        if kind == "surface" {
            if let Some(id) = track.key.paint {
                put_track(vm, &mut node, track, clock, "fill", paints[id].clone())?;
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
        if let Some(Payload::Attributes(attrs)) = &track.values[0] {
            node.name = if attrs.iter().any(|(k, _)| k == "r") {
                "circle".into()
            } else {
                "ellipse".into()
            };
            node.attrs.extend(attrs.iter().cloned());
        } else {
            let values: Vec<String> = track
                .values
                .iter()
                .map(|v| match v {
                    Some(Payload::Path(path)) => path.clone(),
                    _ => "M0 0".into(),
                })
                .collect();
            if let Some(timing) = track.clock.as_ref().filter(|t| {
                vm.options.optimization == 2
                    && !track.linear
                    && shape.kind == Kind::Mesh
                    && t.times.windows(2).all(|p| p[0] < p[1])
                    && plain_mesh(style, &node)
                    && values.windows(2).any(|w| w[0] != w[1])
            }) {
                mesh_motion(vm, &mut node, timing, &values)?;
            } else {
                put_track(vm, &mut node, track, clock, "d", values)?;
            }
        }
    }
    if vm.options.optimization != 0 && node.name == "path" {
        if let Some(d) = node.attrs.get_mut("d") {
            *d = encoding::static_path(vm, shape.at, d)?
        }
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
        for (k, v) in &surface.attrs {
            if geometry(k) {
                part.attrs.insert(k.clone(), v.clone());
            }
        }
        for animation in &surface.children {
            if animation
                .attrs
                .get("attributeName")
                .is_some_and(|v| geometry(v))
            {
                part.children.push(animation.clone());
            }
        }
        clip.children.push(part);
    }
    let mut defs = Node::new("defs", at);
    defs.children.push(clip);
    defs
}

fn shadow(
    vm: &mut Vm,
    at: usize,
    id: &str,
    clock: Option<&Clock>,
    values: Vec<String>,
) -> Result<Node> {
    let mut node = Node::new("path", at);
    node.projected = true;
    node.attrs = Attrs::from([
        ("d".into(), values[0].clone()),
        ("fill".into(), "#000".into()),
        ("fill-opacity".into(), "0.25".into()),
        ("clip-path".into(), format!("url(#{id})")),
        ("stroke".into(), "none".into()),
        ("fill-rule".into(), "nonzero".into()),
    ]);
    if let Some(clock) = clock.filter(|_| values.iter().any(|s| s != &values[0])) {
        let (timing, values, linear) = path_motion(vm, at, clock, values)?;
        node.children
            .push(animation(vm, at, &timing, "d", values, linear)?);
    }
    Ok(node)
}

fn account(vm: &mut Vm, node: &mut Node, file: usize, calls: &[(String, usize)]) -> Result<()> {
    node.file = file;
    if node.calls.is_empty() {
        node.calls = calls.to_vec();
    }
    for value in node.attrs.values() {
        let n = value.encode_utf16().count();
        if n > vm.limits.string {
            return Err(vm.exceeded(node.at, "string", n));
        }
        vm.charge(node.at, 1 + n / 64, 96)?;
    }
    // The root of each output is charged when the scene compiler pushes it.
    for child in &mut node.children {
        // The scene compiler already charged the live panel artwork.
        if child.name == "!panel-artwork" {
            continue;
        }
        vm.node_count += 1;
        if vm.node_count > vm.limits.nodes {
            return Err(vm.exceeded(child.at, "nodes", vm.node_count));
        }
        vm.charge(child.at, 1, 320 + 8 * node.calls.len())?;
        account(vm, child, file, &node.calls)?;
    }
    Ok(())
}

fn paint_layer(track: &Track) -> usize {
    match track.key.channel {
        "surface" => 0,
        "hidden" => 1,
        "stroke" => 2,
        _ => 3,
    }
}

fn assemble(
    vm: &mut Vm,
    scene: &Scene,
    styles: &[ShapeStyle],
    paints: &[Vec<String>],
    clock: Option<&Clock>,
    schedule: &Schedule,
) -> Result<Vec<Node>> {
    let start = vm.options.profile3d.then(std::time::Instant::now);
    let tracks = schedule::project(vm, scene, styles, paints, clock)?;
    let group_meshes = vm.options.optimization == 2 && clock.is_some();
    let mut candidates = groups::Candidates::default();
    let mut shadows = shadows::tracks(vm, scene, styles, &schedule.lights)?;
    if let Some(start) = start {
        vm.render_timings.kernel += start.elapsed();
    }
    let possible = if group_meshes {
        groups::neighbors(vm, scene, &tracks)?
    } else {
        Vec::new()
    };
    let mut tracks = tracks.into_iter().peekable();
    let mut definitions = Vec::new();
    let mut layers: [Vec<Node>; 4] = Default::default();
    // CSS class names follow channel creation order, before the layer sort.
    let mut projection_order = vm.node_count;
    for (index, (shape, style)) in scene.shapes.iter().zip(styles).enumerate() {
        let mut channels: [Vec<Node>; 4] = Default::default();
        let mut panels = Vec::new();
        while let Some(track) = tracks.next_if(|track| track.key.shape == index) {
            let mut node = channel(vm, shape, style, paints, clock, &track)?;
            node.projection_order = projection_order;
            projection_order += 1;
            let layer = paint_layer(&track);
            if style.panel.is_some() && layer == 0 {
                panels.push((track.key.paint, node.clone(), track.visible));
            } else if group_meshes && possible[index] {
                candidates.consider(vm, scene, style, &node, &track)?;
            }
            channels[layer].push(node);
        }
        let mut clip_id = style.clip_id.clone();
        let shadow_track = shadows.remove(&index);
        if shadow_track.is_some() && !channels[0].is_empty() && clip_id.is_none() {
            clip_id = Some(format!("__vela_plane_{}_shadow", vm.space.panel_count));
            vm.space.panel_count += 1;
        }
        if let Some(id) = &clip_id {
            let mut defs = visible_clip(shape.at, id, &channels[0]);
            defs.trace = vec![index];
            account(vm, &mut defs, style.file, &style.calls)?;
            definitions.push(defs);
        }
        if let Some(panel) = &style.panel {
            let panel_id = vm.space.panel_count;
            if !panel.content.is_empty() {
                vm.space.panel_count += 1;
            }
            channels[0] =
                crate::space3d::panel_nodes(vm, scene, index, panel, panels, clock, panel_id)?;
        }
        if let (Some(values), Some(id)) = (shadow_track, clip_id) {
            if !channels[0].is_empty() {
                let mut node = shadow(vm, shape.at, &id, clock, values)?;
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
                if !group_meshes {
                    account(vm, &mut node, style.file, &style.calls)?;
                }
                layer.push(node);
            }
        }
    }
    for layer in layers {
        if !group_meshes {
            definitions.extend(layer);
            continue;
        }
        for mut node in candidates.factor(vm, scene, styles, layer)? {
            let style = &styles[node.trace[0]];
            account(vm, &mut node, style.file, &style.calls)?;
            definitions.push(node);
        }
    }
    Ok(definitions)
}

pub(crate) fn draw(
    vm: &mut Vm,
    scene: &Scene,
    styles: &[ShapeStyle],
    paints: &[Vec<String>],
    clock: Option<&Clock>,
    schedule: &Schedule,
) -> Result<Vec<Node>> {
    let mut clock = clock.cloned();
    if let Some(clock) = &mut clock {
        clock.preserve_cuts = true;
    }
    assemble(vm, scene, styles, paints, clock.as_ref(), schedule).map_err(|mut err| {
        if let Some((_, style)) = scene
            .shapes
            .iter()
            .zip(styles)
            .find(|(s, _)| s.at == err.at)
        {
            err.stack.clone_from(&style.calls);
            err.file = Some(style.file);
            err.details.insert(
                "node".into(),
                serde_json::json!({"name":style.kind,"offset":err.at}),
            );
        }
        err
    })
}
