//! One frame consists of a complete pose, a visibility pass over all projected
//! faces, then an ordered emission pass over the authored shapes.
use super::conics::{self, Ellipse, FULL};
use super::contours::{bit_width, ContourCache};
use super::visibility::{Face, Tree, Visibility};
use super::*;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

#[derive(Default)]
struct Item {
    vertices: Arc<Polygon>,
    oval: Option<Ellipse>,
    clipped: Vec<Interval>,
    faces: Range<usize>,
}

fn local_vertices(
    shape: &Shape,
    view: &View,
    budget: &mut Budget,
    projection: &mut impl VertexCache,
) -> Res<Arc<Polygon>> {
    let at = shape.at;
    let mut fallback = Vec::new();
    let vertices = if let Some(oval) = &shape.oval {
        conics::samples(&mut fallback, oval, at, budget)?
    } else {
        &shape.vertices
    };
    budget.charge(at, vertices.len(), vertices.len() * 120)?;
    projection.local(view, vertices, shape.world_key, || {
        let mut result = Vec::with_capacity(vertices.len());
        for &v in vertices {
            budget.poll(at)?;
            result.push(view.local(v));
        }
        Ok(result)
    })
}

fn project_items(
    scene: &Scene,
    view: &View,
    budget: &mut Budget,
    projection: &mut impl VertexCache,
) -> Res<Vec<Item>> {
    let n = scene.shapes.len();
    let mut items = Vec::with_capacity(n);
    let mut disks = Vec::new();
    for (i, shape) in scene.shapes.iter().enumerate() {
        budget.charge(shape.at, 1, 256)?;
        let mut item = Item::default();
        if shape.simple_stroke {
            if let Some(oval) = shape.oval {
                item.oval = conics::project(view, &oval, scene.digits)?;
            }
        }
        if let Some(oval) = &item.oval {
            item.clipped = oval.clipped(view);
            if !shape.faces.is_empty() {
                if item.clipped.is_empty() {
                    disks.push(i);
                } else {
                    item.oval = None;
                }
            }
        }
        if item.oval.is_none() {
            item.vertices = local_vertices(shape, view, budget, projection)?;
        }
        items.push(item);
    }

    // An isolated disk can use an analytic fill. For a potential occluder
    // the drawn outline must coincide with the occluding polygon.
    if disks.is_empty() || n < 2 {
        return Ok(items);
    }
    budget.charge(scene.at, n * bit_width(n), n * 192)?;
    let mut boxes = Vec::with_capacity(n);
    for item in &items {
        budget.poll(scene.at)?;
        if let Some(oval) = &item.oval {
            boxes.push(oval.bounds());
            continue;
        }
        let inf = f64::INFINITY;
        let mut bounds = [inf, inf, -inf, -inf];
        for &v in item.vertices.iter() {
            budget.poll(scene.at)?;
            if v[2] < view.camera.near {
                bounds = [-inf, -inf, inf, inf];
                break;
            }
            let p = view.project(v)?;
            for k in 0..2 {
                bounds[k] = bounds[k].min(p[k]);
                bounds[k + 2] = bounds[k + 2].max(p[k]);
            }
        }
        boxes.push(bounds);
    }
    let tree = Tree::new(&boxes, budget, scene.at)?;
    for i in disks {
        if tree.overlaps_other(boxes[i], i, budget)? {
            items[i].oval = None;
            items[i].vertices = local_vertices(&scene.shapes[i], view, budget, projection)?;
        }
    }
    Ok(items)
}

/// Project a validated scene. The host may memoize camera-space positions;
/// each hit is still charged for every input vertex.
pub trait VertexCache {
    fn local(
        &mut self,
        _view: &View,
        _vertices: &[V3],
        _world: Option<[u8; 32]>,
        compute: impl FnOnce() -> Res<Polygon>,
    ) -> Res<Arc<Polygon>> {
        compute().map(Arc::new)
    }
}
impl VertexCache for () {}

pub fn visible(
    scene: &Scene,
    budget: &mut Budget,
    projection: &mut impl VertexCache,
) -> Res<Frame> {
    let view = View::new(scene.camera, scene.lens, scene.viewport)?;
    let mut items = project_items(scene, &view, budget, projection)?;
    let mut frame = Frame::default();
    let mut faces = Vec::new();
    for (item, shape) in items.iter_mut().zip(&scene.shapes) {
        let at = shape.at;
        if item.oval.is_some() {
            continue;
        }
        let first = faces.len();
        for (indices, paint) in &shape.faces {
            budget.charge(at, indices.len(), 256 + 192 * indices.len())?;
            let mut perimeter = Vec::with_capacity(indices.len());
            for &i in indices {
                budget.poll(at)?;
                perimeter.push(item.vertices[i]);
            }
            let points = view.polygon(perimeter, budget, at)?;
            if let Some(face) = Face::create(points, faces.len(), *paint, budget, at)? {
                faces.push(face);
            }
        }
        item.faces = first..faces.len();
    }

    let vis = Visibility::new(&faces, budget, scene.at)?;
    for (i, (item, shape)) in items.iter().zip(&scene.shapes).enumerate() {
        let at = shape.at;
        budget.poll(at)?;
        if let Some(oval) = &item.oval {
            frame.curve(i, oval, &item.clipped, scene, &vis, budget)?;
            continue;
        }
        if matches!(shape.kind, Kind::Point | Kind::Text) {
            let p = item.vertices[0];
            if view.contains(p) {
                let q = view.project(p)?;
                if vis.visible(q, at, budget)? {
                    frame.push(
                        i,
                        "anchor",
                        None,
                        Payload::Anchor(paths::point(q, scene.digits)),
                    );
                }
            }
            continue;
        }
        frame.surfaces(i, &faces[item.faces.clone()], scene, &vis, budget)?;
        if shape.paths.is_empty() {
            continue;
        }
        let mut contours;
        let selected = if shape.contours.filter() {
            contours = ContourCache::prepare(shape, budget)?;
            contours.select(shape, &shape.vertices, &view, budget)?
        } else {
            &[]
        };
        let mut hidden = paths::Polyline::default();
        let payload = paths::outlines(
            shape,
            &item.vertices,
            &view,
            &vis,
            scene.digits,
            budget,
            selected,
            &mut hidden,
        )?;
        if !hidden.is_empty() {
            budget.string(at, hidden.len())?;
            frame.push(i, "hidden", None, Payload::Path(hidden));
        }
        if let Payload::Path(path) = &payload {
            if path.is_empty() {
                continue;
            }
            budget.string(at, path.len())?;
        }
        frame.push(i, "stroke", None, payload);
    }
    Ok(frame)
}

impl Frame {
    fn push(&mut self, shape: usize, channel: &'static str, paint: Paint, payload: Payload) {
        self.entries.push(Entry {
            shape,
            channel,
            paint,
            payload,
        });
    }

    fn curve(
        &mut self,
        i: usize,
        oval: &Ellipse,
        clipped: &[Interval],
        scene: &Scene,
        vis: &Visibility<'_>,
        budget: &mut Budget,
    ) -> Res<()> {
        let shape = &scene.shapes[i];
        let at = shape.at;
        let arcs = if shape.faces.is_empty() {
            oval.visible(clipped, vis, budget, at)?
        } else {
            FULL.to_vec()
        };
        if arcs.is_empty() {
            return Ok(());
        }
        let payload = if arcs == FULL && !shape.paint_server {
            oval.payload(scene.digits)
        } else {
            budget.charge(at, arcs.len(), arcs.len() * 320)?;
            let (data, verbs) = oval.path(&arcs, scene.digits, budget, at)?;
            budget.string(at, data.len())?;
            if data.is_empty() {
                return Ok(());
            }
            Payload::Arc {
                data: data.into(),
                verbs: verbs.into(),
            }
        };
        if let Some((_, color)) = shape.faces.first() {
            self.push(i, "surface", *color, payload.clone());
        }
        if !shape.paths.is_empty() {
            self.push(i, "stroke", None, payload);
        }
        Ok(())
    }

    fn surfaces(
        &mut self,
        i: usize,
        faces: &[Face],
        scene: &Scene,
        vis: &Visibility<'_>,
        budget: &mut Budget,
    ) -> Res<()> {
        struct Fill {
            color: usize,
            pieces: Vec<Polygon>,
        }
        let at = scene.shapes[i].at;
        // Hash only for lookup. Keep first-surviving-face order, including
        // empty piece lists for fully occluded painted faces.
        let mut slots = HashMap::new();
        let mut fills = Vec::new();
        for face in faces {
            let Some(color) = face.color else { continue };
            let index = *slots.entry(color).or_insert_with(|| {
                fills.push(Fill {
                    color,
                    pieces: Vec::new(),
                });
                fills.len() - 1
            });
            let fill = &mut fills[index];
            fill.pieces.extend(vis.surface(face, at, budget)?);
        }
        for fill in fills {
            let path = paths::boundary(&fill.pieces, scene.digits, budget, at)?;
            if !path.is_empty() {
                self.push(i, "surface", Some(fill.color), Payload::Path(path));
            }
        }
        Ok(())
    }
}
