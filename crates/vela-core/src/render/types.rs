pub(crate) type SourceId = usize;
pub(crate) type V3 = [f64; 3];
pub(crate) type Polygon = Vec<V3>;
pub(crate) type Bounds = [f64; 4];
pub(crate) type Plane = (V3, f64);
pub(crate) type Interval = (f64, f64);
pub(crate) type Strip = Vec<usize>;
pub(crate) type Paint = Option<usize>;
pub(crate) type Matrix = [V3; 4];
pub(crate) type Rotation = (f64, f64);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Camera {
    pub eye: V3,
    pub target: V3,
    pub up: V3,
    pub near: f64,
    pub far: f64,
    pub at: SourceId,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Lens {
    pub fx: f64,
    pub fy: f64,
    pub cx: f64,
    pub cy: f64,
    pub ortho: bool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Orbit {
    pub angle: f64,
    pub rotations: Vec<Rotation>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Oval {
    pub center: V3,
    pub a: V3,
    pub b: V3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum Kind {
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
pub(crate) struct Contours {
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
pub(crate) struct Shape {
    pub vertices: Polygon,
    pub oval: Option<Oval>,
    pub at: SourceId,
    pub kind: Kind,
    pub motion: Option<usize>,
    pub faces: Vec<(Strip, Paint)>,
    pub paths: Vec<Strip>,
    pub simple_stroke: bool,
    pub round_cap: bool,
    pub paint_server: bool,
    pub contours: Contours,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Motion {
    pub shape: usize,
    pub track: usize,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Scene {
    pub at: SourceId,
    pub camera: Camera,
    pub lens: Lens,
    pub viewport: Option<Bounds>,
    pub orbit: Option<Orbit>,
    pub shapes: Vec<Shape>,
    pub digits: i32,
    pub dynamic: bool,
    pub cameras: Vec<Camera>,
    pub lenses: Vec<Lens>,
    pub transforms: Vec<Vec<Matrix>>,
    pub motions: Vec<Motion>,
}

pub(crate) type Attributes = Vec<(String, String)>;
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Payload {
    Path(String),
    Line(String, String),
    Attributes(Attributes),
    Anchor(String, String),
}

// Stable input face/edge provenance, independent of compacted frame indices.
pub(crate) type Trace = Vec<[i64; 4]>;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Entry {
    pub shape: usize,
    pub channel: &'static str,
    pub paint: Paint,
    pub payload: Payload,
    pub trace: Trace,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Frame {
    pub continuous: bool,
    pub entries: Vec<Entry>,
}

#[derive(Clone, Debug)]
pub(crate) struct Rendered {
    pub parallel_frames: usize,
    pub frames: Vec<Frame>,
    pub frame_refs: Vec<usize>,
}
