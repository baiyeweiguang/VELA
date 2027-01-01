//! Ordered CPU rendering of numerical Frame IR in premultiplied sRGB RGBA8.
//!
//! Antialiasing and curve subdivision in a raster library may depend on its
//! clip. The reference grid is therefore fixed in **global device space**.
//! A query only selects cells of that grid. It never changes the camera,
//! gradient phase, clipping or arithmetic used for any individual pixel.
mod cache;
mod cpu;
mod keys;

mod plan;
mod rect;
mod vector;

#[cfg(test)]
mod tests;

pub use cache::RenderCache;
pub(crate) use cpu::path_bounds;
pub use plan::{inspect, Candidate, FrameIr};
pub(crate) use plan::{pages::cached_columns, pages::workspace as column_workspace, SpatialIndex};
pub(crate) use vector::scratch as vector_scratch;

use crate::scene::{CancelToken, Error, Frame, FrameSpec, Result, Scene, Stats};

pub(crate) const CELL: u32 = 256;

/// Global, half-open cell extent for a validated device region. Do not
/// narrow the sampling domain to the user crop until after rasterization.
pub(crate) fn cell_bounds([x, y, w, h]: [u32; 4]) -> [u32; 4] {
    [
        x / CELL * CELL,
        y / CELL * CELL,
        (x + w).div_ceil(CELL) * CELL,
        (y + h).div_ceil(CELL) * CELL,
    ]
}

pub fn render(
    scene: &Scene,
    spec: &FrameSpec,
    cache: &RenderCache,
    cancel: &CancelToken,
    stats: &mut Stats,
) -> Result<Frame> {
    cancel.check()?;
    let region = spec.region()?;
    scene.validate()?;
    FrameIr::render_validated(scene, spec.viewport_px, region, cache, cancel, stats)
}

/// Differential oracle. Traverse every cell of the full viewport in order,
/// without the page index or cross-cell reuse, and copy only the requested rows.
pub fn reference(
    scene: &Scene,
    spec: &FrameSpec,
    cancel: &CancelToken,
    stats: &mut Stats,
) -> Result<Frame> {
    let region = spec.region()?;
    let full = FrameSpec {
        roi_px: None,
        ..spec.clone()
    };
    let mut ir = FrameIr::plan(scene, &full, cancel)?;
    ir.region = region;
    ir.execute(full.region()?, &RenderCache::new(0), cancel, stats, false)
}

impl FrameIr<'_> {
    /// Keep the retained index behind the same raster boundary as ordinary passes.
    /// Partial observations may be pre-culled and cannot seed a full surface.
    pub(crate) fn render_validated(
        scene: &Scene,
        viewport: [u32; 2],
        region: [u32; 4],
        cache: &RenderCache,
        cancel: &CancelToken,
        stats: &mut Stats,
    ) -> Result<Frame> {
        if scene.nodes.has_columns() {
            return plan::pages::render(scene, viewport, region, cache, cancel, stats);
        }
        FrameIr::from_validated(scene, viewport, region, cancel)?.rasterize(cache, cancel, stats)
    }

    pub fn rasterize(
        &self,
        cache: &RenderCache,
        cancel: &CancelToken,
        stats: &mut Stats,
    ) -> Result<Frame> {
        self.execute(self.region, cache, cancel, stats, true)
    }

    fn execute(
        &self,
        [x, y, w, h]: [u32; 4],
        cache: &RenderCache,
        cancel: &CancelToken,
        stats: &mut Stats,
        indexed: bool,
    ) -> Result<Frame> {
        cancel.check()?;
        let cell = self.cell_size()?;
        let [ox, oy, ow, oh] = self.region;
        let pixels = u64::from(ow) * u64::from(oh);
        stats.add("requested_pixels", pixels);
        for key in [
            "computed_pixels",
            "tile_hits",
            "tile_draws",
            "ops_drawn",
            "ops_considered",
        ] {
            stats.add(key, 0);
        }
        // Validated frame size bounds the output allocation and device offsets.
        let [width, height] = self.viewport;
        let single = indexed
            && ox % cell == 0
            && oy % cell == 0
            && ow == cell.min(width - ox)
            && oh == cell.min(height - oy);
        let mut buffer = Vec::new();
        if !single {
            let n = pixels as usize * 4;
            buffer
                .try_reserve_exact(n)
                .map_err(|_| Error::new("E_MEMORY_BUDGET", "Cannot allocate frame", 0))?;
            buffer.resize(n, 0);
        }
        let mut backend = cpu::Backend {
            cache,
            optimized: indexed,
            cancel,
            stats,
            viewport: self.viewport,
        };
        for top in (y / cell * cell..y + h).step_by(cell as usize) {
            for left in (x / cell * cell..x + w).step_by(cell as usize) {
                cancel.check()?;
                let tile = [left, top, cell.min(width - left), cell.min(height - top)];
                let (ops, visited) = self.gather(tile, indexed);
                backend.stats.add("ops_considered", visited);
                if single {
                    // Lease the cell itself. Later edits copy only if a reader
                    // still owns these pixels.
                    let pixels = if ops.is_empty() {
                        std::iter::repeat_n(0, pixels as usize * 4).collect()
                    } else {
                        backend.tile(tile, &ops)?
                    };
                    cancel.check()?;
                    return Ok(Frame::from_region(self.region, pixels));
                }
                if !ops.is_empty() {
                    let bytes = backend.tile(tile, &ops)?;
                    copy_region(&bytes, tile, &mut buffer, self.region);
                }
            }
        }
        cancel.check()?;
        Ok(Frame::from_region(self.region, buffer))
    }
}

fn copy_region(src: &[u8], [x, y, w, h]: [u32; 4], dst: &mut [u8], [ox, oy, ow, oh]: [u32; 4]) {
    let left = x.max(ox);
    let right = (x + w).min(ox + ow);
    if left >= right {
        return;
    }
    let count = (right - left) as usize * 4;
    for row in y.max(oy)..(y + h).min(oy + oh) {
        let start = ((row - y) * w + (left - x)) as usize * 4;
        let offset = ((row - oy) * ow + (left - ox)) as usize * 4;
        dst[offset..offset + count].copy_from_slice(&src[start..start + count]);
    }
}
