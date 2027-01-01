use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
pub type Attrs = IndexMap<String, String>;
pub const SVG: &str = "http://www.w3.org/2000/svg";
#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Node {
    #[serde(skip)]
    pub placement: Option<std::sync::Arc<crate::value::Placement>>,
    pub name: String,
    pub attrs: Attrs,
    pub children: Vec<Node>,
    pub value: String,
    pub at: usize,
    pub xlinks: Vec<String>,
    pub fields: IndexMap<String, FieldOrigin>,
    pub projected: bool,
    // Derived numeric data from projection. The serialized document remains
    // independent and untrusted input cannot supply native geometry.
    #[serde(skip)]
    pub projected_geometry: Option<std::sync::Arc<crate::vector::Geometry>>,
    pub projection_order: usize,
    /// Local drawing identity supplied by a vector producer. Unlike paint
    /// order, it need not change when an earlier sibling disappears.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series: Option<(usize, usize, usize)>,
    pub kernel_shape: Option<(usize, usize)>,
    pub target: String,
    pub file: usize,
    pub namespace: String,
    pub offsets: IndexMap<String, usize>,
    pub call_files: Vec<usize>,
    pub calls: Vec<(String, usize)>,
    pub trace: Vec<usize>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct FieldOrigin {
    pub kind: String,
    pub at: usize,
    pub value: usize,
    pub binding: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub overrides: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub argument: Option<(usize, usize)>,
}

impl Node {
    pub fn new(name: &str, at: usize) -> Self {
        Self {
            name: name.into(),
            at,
            namespace: SVG.into(),
            ..Self::default()
        }
    }
    /// Library-produced vectors have their own origin and stable paint order.
    /// Keep the original public fields and their serialized form for old caches.
    pub fn generated_order(&self) -> Option<usize> {
        self.projected.then_some(self.projection_order)
    }
    pub fn rebase_order(&mut self, old: usize, current: usize) {
        if let Some(relative) = self.generated_order().and_then(|i| i.checked_sub(old)) {
            self.projection_order = current.saturating_add(relative);
        }
    }
    pub fn is_href(&self, name: &str) -> bool {
        name == "href"
            || self.xlinks.iter().any(|k| k == name)
            || (name == "xlink:href" && self.projected)
    }
    pub fn local(&self) -> &str {
        self.name.rsplit(':').next().unwrap()
    }
    pub fn is_element(&self) -> bool {
        !self.name.starts_with('!')
    }
}

pub mod encoding;
