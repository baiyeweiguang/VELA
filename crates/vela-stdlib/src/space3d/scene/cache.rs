//! Fingerprint frozen geometry, camera, style, lighting and panel
//! artwork at the observation time. Keep source positions separate so
//! moving a declaration does not require a new visibility calculation.
use super::*;
use sha2::{Digest, Sha256};
use std::io::Write;

// Separate the panel geometry from the live artwork. The VM
// executes it before every render, so all side effects and source metadata
// belong to this build, including when the projection itself is reused.
fn restore_artwork(nodes: &mut [Node], content: &mut HashMap<usize, Vec<Node>>) -> Result<()> {
    for n in nodes {
        if let Some(i) = n
            .children
            .iter()
            .position(|child| child.name == "!panel-artwork")
        {
            let art = n.children[i]
                .value
                .parse()
                .ok()
                .and_then(|i: usize| content.remove(&i))
                .ok_or_else(|| invalid(n.at, "Invalid panel artwork reference"))?;
            // The VM already charged and validated these nodes at their
            // authored locations in panels::collect.
            n.children.splice(i..=i, art);
        } else {
            restore_artwork(&mut n.children, content)?;
        }
    }
    Ok(())
}
impl Collection {
    fn positions(&mut self, mut visit: impl FnMut(&mut usize)) {
        visit(&mut self.scene.at);
        visit(&mut self.scene.camera.at);
        for (shape, style) in self.scene.shapes.iter_mut().zip(&mut self.styles) {
            visit(&mut shape.at);
            for (_, at) in &mut style.calls {
                visit(at);
            }
            if let Some(panel) = &mut style.panel {
                if let Some(marker) = panel.content.first_mut() {
                    visit(&mut marker.at);
                }
            }
        }
    }
    pub(super) fn draw<H: Host>(
        &mut self,
        vm: &mut H,
        lights: &[ShadowLight],
    ) -> Result<Vec<Node>> {
        let mut artwork = HashMap::new();
        for (i, style) in self.styles.iter_mut().enumerate() {
            if let Some(panel) = style.panel.as_mut().filter(|p| !p.content.is_empty()) {
                let mut marker = Node::new("!panel-artwork", self.scene.shapes[i].at);
                marker.value = i.to_string();
                artwork.insert(i, std::mem::replace(&mut panel.content, vec![marker]));
            }
        }
        let mut nodes = self.project(vm, lights)?;
        if !artwork.is_empty() {
            restore_artwork(&mut nodes, &mut artwork)?;
        }
        Ok(nodes)
    }
    fn project<H: Host>(&mut self, vm: &mut H, lights: &[ShadowLight]) -> Result<Vec<Node>> {
        if !vm.cached() {
            return projection::draw(vm, &self.scene, &self.styles, &self.paints, lights);
        }
        let mut indexes = HashMap::new();
        let mut positions = vec![];
        self.positions(|at| {
            *at = *indexes.entry(*at).or_insert_with(|| {
                positions.push(*at);
                positions.len() - 1
            });
        });
        let mut hash = Sha256::new();
        hash.update(self.scene.geometry_key());
        for shape in &self.scene.shapes {
            hash.update(shape.at.to_le_bytes());
        }
        write!(hash, "{:?}", (&self.styles, &self.paints, lights)).expect("hash writer");
        self.positions(|at| *at = positions[*at]);
        vm.cached_nodes(format!("{:x}", hash.finalize()), positions, |vm| {
            projection::draw(vm, &self.scene, &self.styles, &self.paints, lights)
        })
    }
}
