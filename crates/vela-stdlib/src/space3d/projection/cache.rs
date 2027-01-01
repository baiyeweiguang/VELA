//! Cache each space in its native coordinate system. Camera-local positions
//! do not depend on focal length or occluders. Visibility needs the entire
//! pose, but never the source offsets, live artwork or paint strings.
use super::*;
use crate::binding::Host;
use crate::{ports::Ports, vector::Stats};
use sha2::{Digest, Sha256};
use std::sync::Arc;

#[derive(Default)]
pub(super) struct Projection<'a> {
    ports: Option<&'a Ports>,
    hits: u64,
    builds: u64,
}
impl<'a> Projection<'a> {
    pub fn new(ports: Option<&'a Ports>) -> Self {
        Self {
            ports,
            ..Default::default()
        }
    }

    pub fn report(self, stats: &mut Stats) {
        if self.hits != 0 {
            stats.add("space3d_view_hits", self.hits);
        }
        if self.builds != 0 {
            stats.add("space3d_view_builds", self.builds);
        }
    }
}

impl VertexCache for Projection<'_> {
    fn local(
        &mut self,
        view: &View,
        vertices: &[V3],
        world: Option<[u8; 32]>,
        compute: impl FnOnce() -> Res<Polygon>,
    ) -> Res<Arc<Polygon>> {
        let Some(ports) = self.ports else {
            return compute().map(Arc::new);
        };
        let [right, up, forward] = view.axes;
        let matrix = [right, up, forward, view.camera.eye];
        let key = match world {
            Some(id) => Sha256::new()
                .chain_update(b"mesh-view-id")
                .chain_update(id)
                .chain_update(vertex_key(b"view", &matrix, &[]))
                .finalize()
                .into(),
            None => vertex_key(b"mesh-view", &matrix, vertices),
        };
        if let Some(hit) = ports.spatial(key) {
            self.hits += 1;
            return Ok(hit);
        }
        let value = Arc::new(compute()?);
        self.builds += 1;
        ports.put_spatial(key, value.clone(), size_of_val(vertices));
        Ok(value)
    }
}

struct Visible {
    frame: Arc<Frame>,
    steps: usize,
    bytes: usize,
}
pub(super) fn visibility<H: Host>(
    vm: &mut H,
    scene: &Scene,
    compute: impl FnOnce(&mut H, &Scene) -> crate::Result<Frame>,
) -> crate::Result<Arc<Frame>> {
    let Some(ports) = vm.ports().cloned() else {
        return compute(vm, scene).map(Arc::new);
    };
    let mut h = Sha256::new();
    h.update(scene.geometry_key());
    h.update(vm.budget().limits.string.to_le_bytes());
    let key = h.finalize().into();
    if let Some(hit) = ports.spatial::<Visible>(key) {
        // Preserve the exact failure site by executing when the logical
        // charges would no longer fit after an unrelated source edit.
        if hit.steps <= vm.budget().limits.steps.saturating_sub(vm.budget().steps)
            && hit.bytes
                <= vm
                    .budget()
                    .limits
                    .allocation
                    .saturating_sub(vm.budget().allocated)
        {
            vm.budget().charge(scene.at, hit.steps, hit.bytes)?;
            vm.counters().scenes += 1;
            vm.counters().frames += 1;
            vm.counters().steps += hit.steps;
            vm.counters().allocated += hit.bytes;
            vm.stats().add("space3d_visibility_hits", 1);
            return Ok(hit.frame.clone());
        }
    }
    let (steps, allocated) = (vm.budget().steps, vm.budget().allocated);
    let frame = Arc::new(compute(vm, scene)?);
    vm.stats().add("space3d_visibility_builds", 1);
    let hit = Visible {
        frame: frame.clone(),
        steps: vm.budget().steps - steps,
        bytes: vm.budget().allocated - allocated,
    };
    ports.put_spatial(key, Arc::new(hit), frame.bytes());
    Ok(frame)
}
