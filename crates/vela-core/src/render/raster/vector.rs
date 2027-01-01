//! A vector layer carries an already resolved numerical tree. The raster
//! backend does not parse XML, run scripts, play animations or load resources.
use crate::scene::{compose, Error, NodeKind, Result, Scene, Transform as Matrix, VectorLayer};
use resvg::usvg;
use tiny_skia::{Pixmap, Transform};

pub(super) fn matrix(xf: Matrix) -> Transform {
    let [a, b, c, d, x, y] = xf.map(|v| v as f32);
    Transform::from_row(a, b, c, d, x, y)
}

pub(super) fn paint(layer: &VectorLayer, xf: Matrix, tile: [u32; 4], dst: &mut Pixmap) {
    let ts = matrix(xf).post_translate(-(tile[0] as f32), -(tile[1] as f32));
    resvg::render(&layer.tree, ts, &mut dst.as_mut());
}

pub(crate) fn scratch(scene: &Scene, viewport: [u32; 2]) -> Result<usize> {
    // Layers execute serially. A cached surface is charged to RenderCache.
    if scene.nodes.columns().is_some() {
        return Ok(0);
    }
    let mut peak = 0;
    let mut stack = vec![(&scene.nodes, super::plan::view(scene, viewport))];
    while let Some((nodes, parent)) = stack.pop() {
        for node in nodes.authored() {
            match &node.kind {
                NodeKind::Draw { .. } => (),
                NodeKind::Group(children) => {
                    stack.push((children, compose(parent, node.transform)))
                }
                NodeKind::Vector(layer) => {
                    let xf = compose(parent, node.transform);
                    peak = peak.max(check(layer, xf, viewport, node.origin)?);
                }
            }
        }
    }
    Ok(peak)
}

// Bound offscreen buffers before entering the library. A pattern's device
// size can be arbitrarily larger than its destination, even for a 1px ROI.
pub(super) fn check(
    layer: &VectorLayer,
    xf: Matrix,
    viewport: [u32; 2],
    at: usize,
) -> Result<usize> {
    let [w, h] = viewport;
    let fail = || {
        Error::new(
            "E_MEMORY_BUDGET",
            "SVG effect surface exceeds the CPU rendering budget",
            at,
        )
    };
    let ts = matrix(xf);
    if !ts.is_valid() {
        return Err(Error::new(
            "E_NUMERIC",
            "SVG viewport transform exceeds the CPU range",
            at,
        ));
    }
    if layer.whole_surface() && u64::from(w) * u64::from(h) > 1 << 24 {
        return Err(fail());
    }
    let mut peak = 0;
    let mut budget = 1_000_000;
    let mut stack = vec![(layer.tree.root(), ts, 0usize, 0usize)];
    while let Some((group, parent, depth, allocated)) = stack.pop() {
        if depth > 128 || group.children().len() > budget {
            return Err(fail());
        }
        budget -= group.children().len();
        let xf = parent.pre_concat(group.transform());
        let mut bytes = allocated;
        if group.should_isolate() {
            let rect = group.layer_bounding_box().transform(xf).ok_or_else(fail)?;
            let filters: usize = group.filters().iter().map(|f| f.primitives().len()).sum();
            // Ordinary layers are clamped by resvg to five times the cell
            // in each dimension. Filters can retain intermediate images.
            let [a, b] = if layer.whole_surface() {
                [w, h]
            } else {
                [super::CELL; 2]
            };
            let span = |d: f32, bound: u32| {
                (d.ceil() as usize)
                    .saturating_add(4)
                    .min(bound as usize * 5)
            };
            let pixels = span(rect.width(), a).saturating_mul(span(rect.height(), b));
            let planes = if filters == 0 { 2 } else { filters + 5 };
            bytes = bytes.saturating_add(pixels.saturating_mul(4 * planes));
            if bytes > 512 << 20 {
                return Err(fail());
            }
        }
        peak = peak.max(bytes);
        if let Some(mask) = group.mask() {
            stack.push((mask.root(), xf, depth + 1, bytes));
        }
        for node in group.children() {
            match node {
                usvg::Node::Group(g) => stack.push((g, xf, depth + 1, bytes)),
                usvg::Node::Text(text) => stack.push((text.flattened(), xf, depth + 1, bytes)),
                usvg::Node::Image(_) => (),
                usvg::Node::Path(path) => {
                    for paint in [
                        path.fill().map(|f| f.paint()),
                        path.stroke().map(|s| s.paint()),
                    ] {
                        if let Some(usvg::Paint::Pattern(pattern)) = paint {
                            let (sx, sy) = xf.pre_concat(pattern.transform()).get_scale();
                            let rect = pattern.rect();
                            let pixels = (rect.width() * sx).round() * (rect.height() * sy).round();
                            if !pixels.is_finite() || pixels > (1 << 24) as f32 {
                                return Err(fail());
                            }
                            let nested = bytes.saturating_add(4 * pixels as usize);
                            if nested > 512 << 20 {
                                return Err(fail());
                            }
                            stack.push((
                                pattern.root(),
                                Transform::from_scale(sx, sy),
                                depth + 1,
                                nested,
                            ));
                        }
                    }
                }
            }
        }
    }
    // Additional scratch beyond the fixed-size renderer's normal cells.
    if layer.whole_surface() {
        peak = peak.saturating_add(w as usize * h as usize * 8);
    }
    Ok(peak.saturating_add(layer.image_bytes))
}
