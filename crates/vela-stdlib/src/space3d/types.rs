use std::sync::Arc;
pub type SourceId = usize;
pub use crate::geometry::V3;
pub type Polygon = Vec<V3>;
pub type Bounds = [f64; 4];
pub type Plane = (V3, f64);
pub type Interval = (f64, f64);
pub type Strip = Vec<usize>;
pub type Paint = Option<usize>;
pub type Matrix = [V3; 4];
pub type Rotation = (f64, f64);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Camera {
    pub eye: V3,
    pub target: V3,
    pub up: V3,
    pub near: f64,
    pub far: f64,
    pub at: SourceId,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Lens {
    pub fx: f64,
    pub fy: f64,
    pub cx: f64,
    pub cy: f64,
    pub ortho: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Oval {
    pub center: V3,
    pub a: V3,
    pub b: V3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    Line,
    Polyline,
    Polygon,
    Mesh,
    Rect,
    Circle,
    Ellipse,
    Point,
    Text,
}

#[derive(Clone, Debug, Default)]
pub struct Contours {
    pub silhouette: bool,
    pub crease: bool,
    pub material: bool,
    pub border: bool,
    pub hidden: bool,
    pub textured: bool,
    pub crease_cosine: f64,
    pub groups: Strip,
}

impl Contours {
    pub fn filter(&self) -> bool {
        self.silhouette || self.crease || self.material || self.border
    }
}

#[derive(Clone, Debug, Default)]
pub struct Shape {
    pub vertices: Arc<Polygon>,
    // Projection is keyed by world-space content, never its source offset.
    pub world_key: Option<[u8; 32]>,
    pub topology_key: Option<[u8; 32]>,
    pub oval: Option<Oval>,
    pub at: SourceId,
    pub kind: Kind,
    pub faces: Vec<(Strip, Paint)>,
    pub paths: Vec<Strip>,
    pub simple_stroke: bool,
    pub round_cap: bool,
    pub paint_server: bool,
    pub contours: Contours,
}

#[derive(Clone, Debug, Default)]
pub struct Scene {
    pub at: SourceId,
    pub camera: Camera,
    pub lens: Lens,
    pub viewport: Option<Bounds>,
    pub shapes: Vec<Shape>,
    pub digits: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Payload {
    Path(super::paths::Polyline),
    Line([f64; 4]),
    Anchor([f64; 2]),
    Oval {
        center: [f64; 2],
        radii: [f64; 2],
        rotation: f64,
    },
    Arc {
        data: Arc<str>,
        verbs: Arc<[crate::path::Verb]>,
    },
}

#[derive(Debug, PartialEq)]
pub struct Entry {
    pub shape: usize,
    pub channel: &'static str,
    pub paint: Paint,
    pub payload: Payload,
}

#[derive(Debug, Default, PartialEq)]
pub struct Frame {
    pub entries: Vec<Entry>,
}
