//! Immutable, numerical scene programs and ordered CPU execution.
pub(crate) use super::columns::Columns;
pub use super::columns::SceneNodes;
use serde::Serialize;
use std::{collections::BTreeMap, sync::Arc};

pub type Bindings = BTreeMap<String, f64>;
pub use vela_stdlib::vector::*;
pub(crate) fn compose([a, b, c, d, e, f]: Transform, [x, y, z, w, u, v]: Transform) -> Transform {
    [
        a * x + c * y,
        b * x + d * y,
        a * z + c * w,
        b * z + d * w,
        a * u + c * v + e,
        b * u + d * v + f,
    ]
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Scene {
    pub size: [f64; 2],
    pub nodes: SceneNodes,
}
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Node {
    pub origin: usize,
    /// Stable emitted identity. A use instance references its own name,
    /// never a second copy of the definition's ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Arc<str>>,
    pub transform: Transform,
    pub opacity: f64,
    pub clip: Option<Arc<Geometry>>,
    pub kind: NodeKind,
}
#[derive(Debug, Clone, Serialize, PartialEq)]
pub enum NodeKind {
    /// A resolved, immutable SVG display tree for operations which need
    /// document-wide style, text shaping, paint servers or effect layers.
    Vector(Arc<VectorLayer>),
    Draw {
        geometry: Arc<Geometry>,
        fill: Option<Paint>,
        stroke: Option<Stroke>,
        even_odd: bool,
    },
    Group(SceneNodes),
}
/// Re-export a resolved tree with fresh resource IDs unless the original
/// is already safe to insert without collisions (e.g. an embedded image).
#[derive(Debug, Serialize, PartialEq)]
#[serde(untagged)]
pub(crate) enum VectorMarkup {
    Document(String),
    Inline(String),
    Resolved,
}

#[derive(Debug, Serialize)]
pub struct VectorLayer {
    pub(crate) markup: VectorMarkup,
    #[serde(skip)]
    pub(crate) tree: resvg::usvg::Tree,
    // Graphics collapsed into this layer still participate in name lookup.
    #[serde(skip)]
    pub(crate) hidden_ids: Box<[Box<str>]>,
    pub(crate) digest: [u8; 32],
    #[serde(skip)]
    pub(crate) bytes: usize,
    #[serde(skip)]
    pub(crate) image_bytes: usize,
}

impl PartialEq for VectorLayer {
    fn eq(&self, other: &Self) -> bool {
        self.digest == other.digest && self.markup == other.markup
    }
}

impl VectorLayer {
    /// Filtering reads outside a cell and image decoders read a complete
    /// bitmap. Evaluate such effects just once for the global device grid.
    pub(crate) fn whole_surface(&self) -> bool {
        !self.tree.filters().is_empty() || self.image_bytes != 0
    }
}
