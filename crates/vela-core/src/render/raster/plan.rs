//! The Frame IR owns the view-specific spatial ranges, borrowing only
//! immutable geometry and paints. It contains no language, VM or SVG state.
pub(super) mod pages;
mod spatial;
#[cfg(test)]
mod spatial_tests;
pub(crate) use spatial::SpatialIndex;

use super::{
    cache::Key,
    cell_bounds, keys,
    rect::{DrawKey, Fill},
};
use crate::scene::{
    compose, CancelToken, Error, FrameSpec, Geometry, Join, Node, NodeKind, Paint, Result, Scene,
    Stroke, Transform, VectorLayer, Verb,
};
use serde::Serialize;

const PAGE: usize = 32;

/// Conservative device-space envelope including stroke and AA, in paint order.
#[derive(Debug, Clone, Serialize)]
pub struct Candidate {
    pub origin: usize,
    /// Nearest named draw or group and the complete local-to-pixel matrix.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<std::sync::Arc<str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transform_px: Option<Transform>,
    /// [left, top, right, bottom]
    pub bounds_px: [f64; 4],
}

#[derive(Clone, Copy, PartialEq)]
struct Bounds([f64; 4]);

impl Bounds {
    const EMPTY: Self = Self([
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ]);

    fn from_rect([x, y, w, h]: [u32; 4]) -> Self {
        Self([x as f64, y as f64, (x + w) as f64, (y + h) as f64])
    }

    fn union(self, rhs: Self) -> Self {
        let [l, t, r, b] = self.0;
        let [u, v, x, y] = rhs.0;
        Self([l.min(u), t.min(v), r.max(x), b.max(y)])
    }

    fn clipped(self, rhs: Self) -> Self {
        let [l, t, r, b] = self.0;
        let [u, v, x, y] = rhs.0;
        Self([l.max(u), t.max(v), r.min(x), b.min(y)])
    }

    fn intersects(self, rhs: Self) -> bool {
        let [l, t, r, b] = self.clipped(rhs).0;
        l < r && t < b
    }

    fn grow(&mut self, x: f64, y: f64) {
        *self = self.union(Self([x, y, x, y]));
    }
}

pub(super) struct Shape<'a> {
    pub origin: usize,
    pub geometry: &'a Geometry,
    key: std::sync::OnceLock<Key>,
    pub xf: Transform,
    pub anchor: [f64; 2],
}

impl<'a> Shape<'a> {
    fn anchor(geometry: &Geometry) -> [f64; 2] {
        match *geometry {
            Geometry::Rect(x, y, ..) | Geometry::Ellipse(x, y, ..) | Geometry::Circle(x, y, _) => {
                [x, y]
            }
            Geometry::Path(ref path) => match path[0] {
                Verb::Move(x, y) => [x, y],
                _ => unreachable!("validated path"),
            },
        }
    }

    fn new(geometry: &'a Geometry, xf: Transform, origin: usize) -> Self {
        let anchor = Self::anchor(geometry);
        Self {
            origin,
            geometry,
            key: std::sync::OnceLock::new(),
            xf,
            anchor,
        }
    }

    pub(super) fn key(&self) -> Key {
        *self.key.get_or_init(|| keys::path(self.geometry))
    }

    // Use control hulls (including open subpaths) and expand in local
    // space for square caps and miters before applying the full affine.
    fn bounds(
        geometry: &Geometry,
        xf: Transform,
        origin: usize,
        stroke: Option<&Stroke>,
    ) -> Result<Bounds> {
        // Use exactly the same origin as the raster path. Adding the width
        // before a large opposite translation can lose the whole rectangle.
        let [ax, ay] = Self::anchor(geometry);
        let xf = compose(xf, [1., 0., 0., 1., ax, ay]);
        let mut local = Bounds::EMPTY;
        match *geometry {
            Geometry::Rect(_, _, w, h) => local = Bounds([0., 0., w, h]),
            Geometry::Circle(_, _, r) => local = Bounds([-r, -r, r, r]),
            Geometry::Ellipse(_, _, a, b) => local = Bounds([-a, -b, a, b]),
            Geometry::Path(ref verbs) => {
                for v in verbs.iter() {
                    v.visit(|_, points| {
                        for &[x, y] in points {
                            local.grow(x - ax, y - ay);
                        }
                    });
                }
            }
        }
        let reach = stroke.map_or(0., |s| {
            let limit = if s.join == Join::Miter {
                s.miter_limit
            } else {
                1.
            };
            s.width * 0.5 * limit.max(std::f64::consts::SQRT_2)
        });
        let [l, t, r, b] = local.0;
        let [a, b1, c, d, e, f] = xf;
        let mut out = Bounds::EMPTY;
        for x in [l - reach, r + reach] {
            for y in [t - reach, b + reach] {
                let u = a * x + c * y + e;
                let v = b1 * x + d * y + f;
                if !u.is_finite() || !v.is_finite() {
                    return Err(Error::new("E_NUMERIC", "Non-finite device bounds", origin));
                }
                out.grow(u, v);
            }
        }
        let [l, t, r, b] = out.0;
        Ok(Bounds([l - 2., t - 2., r + 2., b + 2.]))
    }
}

// A group passes its clipped scope down, a draw contributes its actual
// envelope. Index construction and replay must agree even at cell edges.
fn place(
    node: &Node,
    parent: Transform,
    limit: Bounds,
    demand: Bounds,
) -> Result<Option<(Transform, Bounds)>> {
    let xf = compose(parent, node.transform);
    let [a, b, c, d, _, _] = xf;
    if !xf.iter().all(|v| v.is_finite()) || !(a * d - b * c).is_finite() {
        return Err(Error::new(
            "E_NUMERIC",
            "Non-finite device transform",
            node.origin,
        ));
    }
    if node.opacity == 0. || a * d == b * c {
        return Ok(None);
    }
    let scope = if let Some(clip) = &node.clip {
        limit.clipped(Shape::bounds(clip, xf, node.origin, None)?)
    } else {
        limit
    };
    if !scope.intersects(demand) {
        return Ok(None);
    }

    if let NodeKind::Vector(layer) = &node.kind {
        // Include markers, text extents and the *output* region of filters.
        // A selected filter still gets its entire input surface at execution.
        let root = layer.tree.root();
        let mut bounds = scope;
        if let Some(rect) = root
            .abs_layer_bounding_box()
            .transform(super::vector::matrix(xf))
        {
            let margin = 2.;
            bounds = bounds.clipped(Bounds([
                f64::from(rect.left()) - margin,
                f64::from(rect.top()) - margin,
                f64::from(rect.right()) + margin,
                f64::from(rect.bottom()) + margin,
            ]));
        }
        return Ok(bounds.intersects(demand).then_some((xf, bounds)));
    }
    if let NodeKind::Draw {
        geometry,
        fill,
        stroke,
        ..
    } = &node.kind
    {
        let stroke = stroke.as_ref().filter(|s| s.width > 0.);
        if fill.is_none() && stroke.is_none() {
            return Ok(None);
        }
        let bounds = Shape::bounds(geometry, xf, node.origin, stroke)?.clipped(scope);
        if !bounds.intersects(demand) {
            return Ok(None);
        }

        Ok(Some((xf, bounds)))
    } else {
        Ok(Some((xf, scope)))
    }
}

pub(super) struct Draw<'a> {
    id: Option<&'a std::sync::Arc<str>>,
    pub shape: Shape<'a>,
    pub key: DrawKey,
    pub fill: Option<&'a Paint>,
    pub stroke: Option<&'a Stroke>,
    pub even_odd: bool,
    bounds: Bounds,
}

impl<'a> Draw<'a> {
    fn new(
        id: Option<&'a std::sync::Arc<str>>,
        shape: Shape<'a>,
        bounds: Bounds,
        fill: Option<&'a Paint>,
        stroke: Option<&'a Stroke>,
        even_odd: bool,
    ) -> Self {
        let stroke = stroke.filter(|s| s.width > 0.);
        let key = match Fill::aligned(&shape, fill, stroke) {
            Some(f) => DrawKey::Rect(f),
            None => DrawKey::Path(keys::draw(shape.key(), &shape.xf, fill, stroke, even_odd)),
        };
        Self {
            id,
            shape,
            key,
            fill,
            stroke,
            even_odd,
            bounds,
        }
    }
}

pub(super) struct Layer<'a> {
    pub opacity: f64,
    pub clip: Option<Shape<'a>>,
}

pub(super) struct Vector<'a> {
    pub layer: &'a VectorLayer,
    pub origin: usize,
    pub xf: Transform,
    id: Option<&'a std::sync::Arc<str>>,
    bounds: Bounds,
}

enum Command<'a> {
    Draw(Draw<'a>),
    Vector(Vector<'a>),
    Composite(Layer<'a>, Pass<'a>),
}

impl Command<'_> {
    fn bounds(&self) -> Bounds {
        match self {
            Self::Draw(d) => d.bounds,
            Self::Vector(v) => v.bounds,
            Self::Composite(_, body) => body.bounds,
        }
    }
}

/// A tile-local ordered list. Pairs are balanced even after culling.
#[derive(Clone, Copy)]
pub(super) enum Op<'a> {
    Draw(&'a Draw<'a>),
    Vector(&'a Vector<'a>),
    Begin(&'a Layer<'a>, usize),
    End,
}

struct Pass<'a> {
    bounds: Bounds,
    pages: Vec<Bounds>,
    commands: Vec<Command<'a>>,
}

impl<'a> Pass<'a> {
    fn empty() -> Self {
        Self {
            bounds: Bounds::EMPTY,
            pages: vec![],
            commands: vec![],
        }
    }

    fn push(&mut self, command: Command<'a>) {
        let bounds = command.bounds();
        if self.commands.len().is_multiple_of(PAGE) {
            self.pages.push(Bounds::EMPTY);
        }
        let page = self.pages.last_mut().unwrap();
        *page = page.union(bounds);
        self.bounds = self.bounds.union(bounds);
        self.commands.push(command);
    }

    fn append(
        &mut self,
        nodes: &'a [Node],
        parent: (Transform, Option<&'a std::sync::Arc<str>>),
        limit: Bounds,
        demand: Bounds,
        cancel: &CancelToken,
        selection: Option<spatial::Selection<'_>>,
    ) -> Result<()> {
        for (node, selected) in spatial::children(nodes, selection) {
            cancel.check()?;
            let id = node.id.as_ref().or(parent.1);
            let Some((xf, bounds)) = place(node, parent.0, limit, demand)? else {
                continue;
            };
            let isolate = node.clip.is_some() || node.opacity < 1.;
            let mut child = Pass::empty();
            let dst = if isolate { &mut child } else { &mut *self };
            match &node.kind {
                NodeKind::Vector(layer) => {
                    dst.push(Command::Vector(Vector {
                        layer,
                        origin: node.origin,
                        xf,
                        id,
                        bounds,
                    }));
                }
                NodeKind::Group(children) => {
                    dst.append(children, (xf, id), bounds, demand, cancel, selected)?
                }
                NodeKind::Draw {
                    geometry,
                    fill,
                    stroke,
                    even_odd,
                } => {
                    dst.push(Command::Draw(Draw::new(
                        id,
                        Shape::new(geometry, xf, node.origin),
                        bounds,
                        fill.as_ref(),
                        stroke.as_ref(),
                        *even_odd,
                    )));
                }
            }
            if !child.commands.is_empty() {
                self.push(Command::Composite(
                    Layer {
                        opacity: node.opacity,
                        clip: node.clip.as_ref().map(|g| Shape::new(g, xf, node.origin)),
                    },
                    child,
                ));
            }
        }
        Ok(())
    }

    fn check(&self, viewport: [u32; 2]) -> Result<()> {
        for command in &self.commands {
            match command {
                Command::Vector(v) => {
                    super::vector::check(v.layer, v.xf, viewport, v.origin)?;
                }
                Command::Composite(_, sub) => sub.check(viewport)?,
                Command::Draw(_) => (),
            }
        }
        Ok(())
    }

    fn gather(&'a self, tile: Bounds, indexed: bool, out: &mut Vec<Op<'a>>, visited: &mut u64) {
        for (bounds, page) in self.pages.iter().zip(self.commands.chunks(PAGE)) {
            if indexed && !bounds.intersects(tile) {
                continue;
            }
            for command in page {
                *visited += 1;
                if !command.bounds().intersects(tile) {
                    continue;
                }
                match command {
                    Command::Draw(d) => out.push(Op::Draw(d)),
                    Command::Vector(v) => out.push(Op::Vector(v)),
                    Command::Composite(layer, pass) => {
                        let begin = out.len();
                        out.push(Op::Begin(layer, 0));
                        pass.gather(tile, indexed, out, visited);
                        if out.len() == begin + 1 {
                            out.pop();
                        } else {
                            out[begin] = Op::Begin(layer, out.len() - begin - 1);
                            out.push(Op::End);
                        }
                    }
                }
            }
        }
    }
}

pub(super) fn view(scene: &Scene, [w, h]: [u32; 2]) -> Transform {
    [
        w as f64 / scene.size[0],
        0.,
        0.,
        h as f64 / scene.size[1],
        0.,
        0.,
    ]
}

pub struct FrameIr<'a> {
    pass: Pass<'a>,
    pub(super) viewport: [u32; 2],
    pub(super) region: [u32; 4],
}

impl<'a> FrameIr<'a> {
    pub fn plan(scene: &'a Scene, spec: &FrameSpec, cancel: &CancelToken) -> Result<Self> {
        cancel.check()?;
        let region = spec.region()?;
        scene.validate()?;
        Self::from_selection(scene, spec.viewport_px, region, cancel, None)
    }

    /// The engine validates the pose once before publishing a frozen scene.
    pub(crate) fn from_validated(
        scene: &'a Scene,
        viewport: [u32; 2],
        region: [u32; 4],
        cancel: &CancelToken,
    ) -> Result<Self> {
        Self::from_selection(scene, viewport, region, cancel, None)
    }

    fn from_selection(
        scene: &'a Scene,
        viewport: [u32; 2],
        region: [u32; 4],
        cancel: &CancelToken,
        selection: Option<spatial::Selection<'_>>,
    ) -> Result<Self> {
        let [w, h] = viewport;
        let mut pass = Pass::empty();
        if selection.is_none() && region == [0, 0, w, h] {
            pass.commands.reserve(scene.nodes.len());
            pass.pages.reserve(scene.nodes.len().div_ceil(PAGE));
        }
        // Include all candidates in the requested grid cells before hashing
        // or planning layer contents. An overlapping later ROI may observe
        // other pixels from the very same cached cell.
        let demand = Bounds(cell_bounds(region).map(f64::from));
        pass.append(
            &scene.nodes,
            (view(scene, viewport), None),
            Bounds::from_rect([0, 0, w, h]),
            demand,
            cancel,
            selection,
        )?;
        Ok(Self {
            pass,
            viewport: [w, h],
            region,
        })
    }

    pub(super) fn gather(&self, tile: [u32; 4], indexed: bool) -> (Vec<Op<'_>>, u64) {
        let mut result = Vec::new();
        let mut visited = 0;
        self.pass
            .gather(Bounds::from_rect(tile), indexed, &mut result, &mut visited);
        (result, visited)
    }

    pub(super) fn cell_size(&self) -> Result<u32> {
        // Validate every selected vector, including those nested in passes.
        // A whole-surface effect with siblings is rendered offscreen, keeping
        // numerical siblings on their ordinary global grid.
        self.pass.check(self.viewport)?;
        if let [Command::Vector(v)] = self.pass.commands.as_slice() {
            if v.layer.whole_surface() {
                return Ok(self.viewport[0].max(self.viewport[1]));
            }
        }
        Ok(super::CELL)
    }

    pub fn candidates(&self) -> Vec<Candidate> {
        self.gather(self.region, true)
            .0
            .into_iter()
            .filter_map(|op| match op {
                Op::Vector(v) => Some(Candidate {
                    origin: v.origin,
                    id: v.id.cloned(),
                    transform_px: Some(v.xf),
                    bounds_px: v.bounds.0,
                }),
                Op::Draw(draw) => Some(Candidate {
                    origin: draw.shape.origin,
                    id: draw.id.cloned(),
                    transform_px: Some(draw.shape.xf),
                    bounds_px: draw.bounds.0,
                }),
                _ => None,
            })
            .collect()
    }
}

pub fn inspect(scene: &Scene, spec: &FrameSpec, cancel: &CancelToken) -> Result<Vec<Candidate>> {
    Ok(FrameIr::plan(scene, spec, cancel)?.candidates())
}
