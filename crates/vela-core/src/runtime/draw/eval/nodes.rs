//! Preserve producer boundaries through ordering and group composition.
use super::*;
use crate::scene::{Columns, SceneNodes};
#[derive(Default)]
pub(super) struct Nodes {
    buffer: Vec<Node>,
    parts: Vec<SceneNodes>,
}

impl Nodes {
    fn flush(&mut self) {
        if !self.buffer.is_empty() {
            self.parts.push(std::mem::take(&mut self.buffer).into());
        }
    }
    pub fn push(&mut self, n: Node) {
        self.buffer.push(n);
    }
    pub fn append(&mut self, c: Arc<Columns>) {
        self.flush();
        self.parts.push(c.into());
    }
    fn finish(mut self) -> SceneNodes {
        if self.parts.is_empty() {
            return self.buffer.into();
        }
        self.flush();
        SceneNodes::concat(self.parts)
    }
}
impl Machine<'_> {
    pub(super) fn collect(&mut self, items: &Block) -> Result<SceneNodes> {
        let mut nodes = Nodes::default();
        self.block(items, &mut nodes)?;
        Ok(nodes.finish())
    }
}
