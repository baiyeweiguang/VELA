//! One frame consists of a complete pose, a visibility pass over all projected
//! faces, then an ordered emission pass over the authored shapes.
use super::conics::{self, Ellipse, FULL};
use super::contours::{bit_width, ContourCache};
use super::visibility::{Face, Tree, Visibility};
use super::*;
use std::collections::HashMap;
use std::ops::Range;

#[derive(Default)]
struct Geometry {
    vertices: Polygon,
    oval: Option<Oval>,
}

#[derive(Default)]
struct Item {
    vertices: Polygon,
    oval: Option<Ellipse>,
    clipped: Vec<Interval>,
    faces: Range<usize>,
}

pub(super) type OvalCache = HashMap<usize, Polygon>;

#[derive(Default)]
pub(super) struct Workspace {
    moved: Vec<Geometry>,
    contours: HashMap<usize, ContourCache>,
    pub ovals: OvalCache,
}

impl Workspace {
    pub fn prepare(scene: &Scene, budget: &mut Budget) -> Res<Self> {
        let mut work = Self::default();
        for (i, shape) in scene.shapes.iter().enumerate() {
            if shape.contours.filter() && !shape.paths.is_empty() {
                work.contours
                    .insert(i, ContourCache::prepare(shape, budget)?);
            }
        }
        Ok(work)
    }

    pub fn worker(&self) -> Self {
        Self {
            contours: self.contours.clone(),
            ..Self::default()
        }
    }

    // Update all geometry before visibility, including objects that use the same track.
    fn update(&mut self, scene: &Scene, i: usize, budget: &mut Budget) -> Res<()> {
        self.moved
            .resize_with(scene.motions.len(), Geometry::default);
        for (motion, geometry) in scene.motions.iter().zip(&mut self.moved) {
            let shape = &scene.shapes[motion.shape];
            let matrix = &scene.transforms[motion.track][i];
            let count = if shape.oval.is_some() {
                3
            } else {
                shape.vertices.len()
            };
            budget.charge(shape.at, count, count * 112)?;
            geometry.vertices.clear();
            let invalid = || {
                Failure::geometry(
                    shape.at,
                    "Transformed coordinates exceed the 3D coordinate range",
                )
            };
            if let Some(src) = shape.oval {
                let oval = Oval {
                    center: transformed_point(matrix, src.center).ok_or_else(invalid)?,
                    a: linear(matrix, src.a),
                    b: linear(matrix, src.b),
                };
                if !(0..3).all(|j| oval.center[j].abs() + norm(oval.a[j], oval.b[j], 0.) <= 1e24) {
                    return Err(invalid());
                }
                geometry.oval = Some(oval);
            } else {
                geometry.vertices.reserve(count);
                for &v in &shape.vertices {
                    budget.poll(shape.at)?;
                    geometry
                        .vertices
                        .push(transformed_point(matrix, v).ok_or_else(invalid)?);
                }
            }
        }
        Ok(())
    }

    fn local_vertices(
        &mut self,
        index: usize,
        shape: &Shape,
        view: &View,
        budget: &mut Budget,
        shared: Option<&OvalCache>,
    ) -> Res<Polygon> {
        let at = shape.at;
        let vertices = if let Some(motion) = shape.motion {
            let geometry = &mut self.moved[motion];
            if let Some(oval) = &geometry.oval {
                conics::samples(&mut geometry.vertices, oval, at, budget)?;
            }
            &geometry.vertices
        } else if let Some(oval) = &shape.oval {
            // A static oval is charged once, at its first non-analytic projection.
            // A worker missing this cache entry must retry the frame in order.
            if let Some(cache) = shared {
                cache
                    .get(&index)
                    .ok_or_else(|| Failure::internal(at, "Uncached static oval"))?
            } else {
                conics::samples(self.ovals.entry(index).or_default(), oval, at, budget)?
            }
        } else {
            &shape.vertices
        };
        budget.charge(at, vertices.len(), vertices.len() * 120)?;
        let mut result = Vec::with_capacity(vertices.len());
        for &v in vertices {
            budget.poll(at)?;
            result.push(view.local(v));
        }
        Ok(result)
    }

    fn project_items(
        &mut self,
        scene: &Scene,
        view: &View,
        budget: &mut Budget,
        shared: Option<&OvalCache>,
    ) -> Res<Vec<Item>> {
        let n = scene.shapes.len();
        let mut items = Vec::with_capacity(n);
        let mut disks = Vec::new();
        for (i, shape) in scene.shapes.iter().enumerate() {
            budget.charge(shape.at, 1, 256)?;
            let mut item = Item::default();
            if shape.simple_stroke {
                let oval = shape
                    .motion
                    .map_or(shape.oval, |index| self.moved[index].oval);
                if let Some(oval) = oval {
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
                item.vertices = self.local_vertices(i, shape, view, budget, shared)?;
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
            for &v in &item.vertices {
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
                items[i].vertices =
                    self.local_vertices(i, &scene.shapes[i], view, budget, shared)?;
            }
        }
        Ok(items)
    }

    pub fn render(
        &mut self,
        scene: &Scene,
        index: usize,
        budget: &mut Budget,
        shared: Option<&OvalCache>,
    ) -> Res<Frame> {
        budget.frame = index;
        let (camera, lens) = scene.pose(index);
        self.update(scene, index, budget)?;
        let view = View::new(camera, lens, scene.viewport)?;
        let mut items = self.project_items(scene, &view, budget, shared)?;
        let mut frame = Frame {
            continuous: true,
            entries: Vec::new(),
        };
        let mut faces = Vec::new();
        let mut source = 0;
        for (item, shape) in items.iter_mut().zip(&scene.shapes) {
            let at = shape.at;
            if !shape.faces.is_empty() || !item.clipped.is_empty() {
                frame.continuous = false;
            } else if frame.continuous {
                for &v in &item.vertices {
                    budget.poll(at)?;
                    if !view.contains(v) {
                        frame.continuous = false;
                        break;
                    }
                }
            }
            if item.oval.is_some() {
                source += shape.faces.len() as i64;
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
                if let Some(mut face) = Face::create(points, faces.len(), *paint, budget, at)? {
                    face.source = source;
                    faces.push(face);
                }
                source += 1;
            }
            item.faces = first..faces.len();
        }

        let vis = Visibility::new(&faces, budget, scene.at)?;
        let animated = scene.orbit.is_some();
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
                            Payload::Anchor(
                                paths::fmt(q[0], scene.digits),
                                paths::fmt(q[1], scene.digits),
                            ),
                            Vec::new(),
                        );
                    }
                }
                continue;
            }
            frame.surfaces(i, &faces[item.faces.clone()], scene, &vis, budget)?;
            if shape.paths.is_empty() {
                continue;
            }
            let selected = if let Some(cache) = self.contours.get_mut(&i) {
                let vertices = shape
                    .motion
                    .map_or(&shape.vertices, |j| &self.moved[j].vertices);
                cache.select(shape, vertices, &view, budget)?
            } else {
                &[]
            };
            let mut trace = Vec::new();
            let mut hidden_trace = Vec::new();
            let mut hidden = String::new();
            let mut payload = paths::outlines(
                shape,
                &item.vertices,
                &view,
                &vis,
                scene.digits,
                animated && frame.continuous,
                budget,
                animated.then_some(&mut trace),
                selected,
                &mut hidden,
                animated.then_some(&mut hidden_trace),
            )?;
            if !hidden.is_empty() {
                budget.string(at, hidden.len())?;
                frame.push(i, "hidden", None, Payload::Path(hidden), hidden_trace);
            }
            if animated {
                if let Payload::Line(a, b) = payload {
                    payload = Payload::Path(format!("M{a}L{b}"));
                }
            }
            if let Payload::Path(path) = &payload {
                if path.is_empty() {
                    continue;
                }
                budget.string(at, path.len())?;
            }
            frame.push(i, "stroke", None, payload, trace);
        }
        Ok(frame)
    }
}

impl Frame {
    fn push(
        &mut self,
        shape: usize,
        channel: &'static str,
        paint: Paint,
        payload: Payload,
        trace: Trace,
    ) {
        self.entries.push(Entry {
            shape,
            channel,
            paint,
            payload,
            trace,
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
        let payload = if scene.orbit.is_none() && arcs == FULL && !shape.paint_server {
            Payload::Attributes(oval.attributes(shape.kind, scene.digits))
        } else {
            budget.charge(at, arcs.len(), arcs.len() * 320)?;
            let path = oval.path(&arcs, scene.digits, budget, at)?;
            budget.string(at, path.len())?;
            if path.is_empty() {
                return Ok(());
            }
            Payload::Path(path)
        };
        if let Some((_, color)) = shape.faces.first() {
            self.push(i, "surface", *color, payload.clone(), Vec::new());
        }
        if !shape.paths.is_empty() {
            self.push(i, "stroke", None, payload, Vec::new());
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
            trace: Trace,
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
                    trace: Vec::new(),
                });
                fills.len() - 1
            });
            let fill = &mut fills[index];
            let trace = scene.orbit.as_ref().map(|_| &mut fill.trace);
            fill.pieces.extend(vis.surface(face, at, trace, budget)?);
        }
        for fill in fills {
            let path = paths::boundary(&fill.pieces, scene.digits, budget, at)?;
            if !path.is_empty() {
                self.push(
                    i,
                    "surface",
                    Some(fill.color),
                    Payload::Path(path),
                    fill.trace,
                );
            }
        }
        Ok(())
    }
}
