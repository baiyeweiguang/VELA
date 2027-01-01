use super::revision::Key;
use crate::raster;
use crate::scene::{
    output, Bindings, CancelToken, Color, Error, Frame, FrameSpec, Geometry, NodeKind, Paint,
    Projection, Result, Scene, SceneNodes, Stats, Time,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    mem::size_of_val,
    sync::{Arc, Mutex},
};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Query {
    Frame(FrameSpec),
    Inspect(FrameSpec),
    /// Check every pixel of this exact time and device region for a single RGBA value.
    Verify {
        spec: FrameSpec,
        rgba: Color,
    },
    Png(FrameSpec),
    /// The full vector scene evaluated at this instant, never reconstructed from pixels.
    Svg(Time),
    Wav {
        at: Time,
        duration: Time,
    },
    Object(Time, super::ObjectQuery),
}
#[derive(Debug, Clone, Serialize)]
pub struct Counterexample {
    pub at_px: [u32; 2],
    pub actual: Color,
}
#[derive(Debug, Clone)]
pub enum Product {
    Frame(Frame),
    Inspect(Arc<[raster::Candidate]>),
    Verified(Option<Counterexample>),
    Png(Arc<[u8]>),
    Svg(Arc<[u8]>),
    Wav(Arc<[u8]>),
    Object(Arc<serde_json::Value>),
}

#[derive(Debug, Clone)]
pub struct Response {
    /// Digest of the project, typed input bindings and any time read.
    pub input_sha256: String,
    pub revision: u64,
    pub product: Product,
    pub stats: Stats,
}

/// The caller supplies all observation inputs together, independently of
/// the parameters that define an instance.
#[derive(Clone, Debug)]
pub struct BoundQuery {
    pub query: Query,
    pub inputs: crate::Inputs,
}
impl From<Query> for BoundQuery {
    fn from(query: Query) -> Self {
        query.with_inputs(Default::default())
    }
}
impl Query {
    pub fn with_inputs(self, inputs: crate::Inputs) -> BoundQuery {
        BoundQuery {
            query: self,
            inputs,
        }
    }

    pub fn spec(&self) -> Option<&FrameSpec> {
        match self {
            Self::Svg(_) | Self::Wav { .. } | Self::Object(..) => None,
            Self::Frame(s) | Self::Inspect(s) | Self::Png(s) | Self::Verify { spec: s, .. } => {
                Some(s)
            }
        }
    }
    pub fn at(&self) -> Time {
        match self {
            Self::Svg(t) | Self::Wav { at: t, .. } | Self::Object(t, _) => *t,
            _ => self.spec().unwrap().at,
        }
    }

    pub(super) fn with_time(&self, at: Time) -> Self {
        let mut copy = self.clone();
        match &mut copy {
            Self::Svg(t) | Self::Object(t, _) => *t = at,
            Self::Wav { at: t, duration } => {
                *t = at;
                *duration = duration.normalized().expect("validated duration");
            }
            Self::Frame(s) | Self::Inspect(s) | Self::Png(s) | Self::Verify { spec: s, .. } => {
                s.at = at
            }
        }
        copy
    }
    pub(super) fn validate(&self) -> Result<()> {
        if let Some(spec) = self.spec() {
            spec.region()?;
        }
        if let Self::Wav { at, duration } = self {
            if at.0 < 0 || duration.0 <= 0 || duration.1 == 0 {
                return Err(Error::new(
                    "E_TIME",
                    "WAV expects a nonnegative start and a positive duration",
                    0,
                ));
            }
        }
        if let Self::Object(_, request) = self {
            request.validate()?;
        }
        if self.at().1 == 0 {
            return Err(Error::new("E_TIME", "Expected nonzero denominator", 0));
        }
        Ok(())
    }

    pub(super) fn audio_bytes(&self, rate: usize) -> usize {
        let Self::Wav { duration, .. } = self else {
            return 0;
        };
        vela_stdlib::audio::export::window_bytes(*duration, rate)
    }

    /// Reserve before running. PNG includes the raw surface, encoder scratch
    /// and compressed bytes. A queued task owns no frame reservation.
    pub(super) fn scratch_bytes(&self, reference: bool) -> usize {
        let bytes = match self {
            Self::Wav { .. } | Self::Svg(_) | Self::Inspect(_) | Self::Object(..) => return 0,
            Self::Png(_) => 16,
            _ => 8,
        };
        let spec = self.spec().unwrap();
        let [_, _, w, h] = spec.region().unwrap();
        let [w, h] = if reference { spec.viewport_px } else { [w, h] };
        (w as usize)
            .saturating_mul(h as usize)
            .saturating_mul(bytes)
    }

    pub(super) fn observe(
        &self,
        frozen: &Frozen,
        cache: Option<&raster::RenderCache>,
        cancel: &CancelToken,
        stats: &mut Stats,
    ) -> Result<Product> {
        if let (Self::Svg(_), Projection::Snapshot(svg)) = (self, &frozen.projection) {
            stats.add("svg_serializations", 1);
            return Ok(Product::Svg(svg.clone()));
        }
        let scene = frozen.scene();
        match self {
            Self::Wav { .. } => unreachable!("audio has no visual observation"),
            Self::Object(_, request) => {
                stats.add("object_observations", 1);
                Ok(Product::Object(Arc::new(request.observe(scene, cancel)?)))
            }
            Self::Inspect(spec) => {
                let items = if cache.is_some() {
                    frozen.plan(spec, cancel, stats)?.candidates()
                } else {
                    raster::inspect(scene, spec, cancel)?
                };
                Ok(Product::Inspect(items.into()))
            }
            Self::Svg(_) => {
                stats.add("svg_serializations", 1);
                Ok(Product::Svg(output::svg(scene)?.into_bytes().into()))
            }
            Self::Frame(spec) => {
                let frame = match cache {
                    None => raster::reference(scene, spec, cancel, stats)?,
                    Some(cache) => frozen.pixels(spec, cache, cancel, stats)?,
                };
                Ok(Product::Frame(frame))
            }
            Self::Png(_) | Self::Verify { .. } => unreachable!("requires a shared frame"),
        }
    }

    /// The scheduler coalesces all requests for the same pixel grid. Only
    /// conversion and the user-supplied assertion remain product-specific.
    pub(super) fn project(&self, frame: &Frame, cancel: &CancelToken) -> Result<Product> {
        cancel.check()?;
        match self {
            Self::Png(_) => Ok(Product::Png(output::png(frame)?.into())),
            Self::Verify { rgba, .. } => {
                let [x, y] = frame.origin_px;
                let [w, h] = frame.size;
                if frame.pixels.len() != w as usize * h as usize * 4 {
                    return Err(Error::new("E_FRAME", "Incomplete frame", 0));
                }
                for (dy, row) in frame.pixels.chunks_exact(w as usize * 4).enumerate() {
                    cancel.check()?;
                    for (dx, pixel) in row.chunks_exact(4).enumerate() {
                        if pixel != rgba {
                            return Ok(Product::Verified(Some(Counterexample {
                                at_px: [x + dx as u32, y + dy as u32],
                                actual: pixel.try_into().unwrap(),
                            })));
                        }
                    }
                }
                Ok(Product::Verified(None))
            }
            _ => unreachable!("not a frame projection"),
        }
    }
}

/// Hash each immutable project only once (see revision.rs). Dynamic input
/// maps are in their semantic order. Numeric types and signed zero are distinct.
pub(super) fn scene_key(project: Key, bindings: &Bindings, at: Time, inputs: &[u8]) -> Key {
    let mut hash = Sha256::new();
    hash.update(b"VELA/scene/strict/1");
    hash.update(project);
    hash.update((inputs.len() as u64).to_le_bytes());
    hash.update(inputs);
    hash.update(at.0.to_le_bytes());
    hash.update(at.1.to_le_bytes());
    for (k, v) in bindings {
        hash.update((k.len() as u64).to_le_bytes());
        hash.update(k.as_bytes());
        hash.update(v.to_bits().to_le_bytes());
    }
    hash.finalize().into()
}

// This is a conservative LRU weight. Shared ports are charged to every cached
// scene which references them so the bound remains valid after any eviction.
pub(super) struct Frozen {
    projection: Projection<Scene>,
    pub bytes: usize,
    layout: Layout,
    index_bytes: usize,
    index: Mutex<Option<Arc<raster::SpatialIndex>>>,
    // No lock or extra tree traversal for all-numeric scenes. Reuse the
    // maximum effect workspace across regions on the same device grid.
    effects: Option<Mutex<EffectBudget>>,
}

#[derive(Default)]
struct Layout {
    count: usize,
    columns: usize,
    deferred: usize,
    depth: usize,
    plan: usize,
    effects: bool,
}

#[derive(Default)]
struct EffectBudget {
    viewport: [u32; 2],
    bytes: usize,
}

impl Frozen {
    fn scene(&self) -> &Scene {
        let Projection::Full(scene) = &self.projection else {
            unreachable!("vector snapshots have a separate work key")
        };
        scene
    }

    pub fn set_svg(&mut self, svg: Arc<[u8]>) {
        self.bytes = self.bytes.saturating_add(svg.len());
        self.projection = Projection::Snapshot(svg);
    }

    /// Estimate worker-owned storage once per scene. Layer surfaces are
    /// reused serially, so their peak is determined by nesting, not count.
    pub fn new(scene: Scene, cache_budget: usize) -> Self {
        fn shape(g: &Geometry) -> usize {
            size_of_val(g)
                + match g {
                    Geometry::Path(path) => size_of_val(path.as_ref()),
                    _ => 0,
                }
        }
        fn brush(p: &Paint) -> usize {
            match p {
                Paint::Solid(_) => 0,
                Paint::Gradient(g) => {
                    let stops = match g.as_ref() {
                        crate::scene::Gradient::Linear { stops, .. }
                        | crate::scene::Gradient::Radial { stops, .. } => stops,
                    };
                    size_of_val(g.as_ref()) + size_of_val(stops.as_ref())
                }
            }
        }
        fn walk(nodes: &SceneNodes, depth: usize, l: &mut Layout) -> usize {
            l.count += nodes.len();
            let mut size = nodes.overhead();
            for part in nodes.fragments() {
                match part {
                    crate::scene::columns::Fragment::Columns(c) => {
                        l.columns += c.len();
                        l.depth = l.depth.max(depth + 1);
                        l.deferred += c.cost() - c.resident_bytes();
                        size += c.cost();
                    }
                    crate::scene::columns::Fragment::Nodes(a) => size += size_of_val(a),
                }
            }
            for node in nodes.authored() {
                let isolated = node.clip.is_some() || node.opacity < 1.;
                let nested = depth + usize::from(isolated);
                l.depth = l.depth.max(nested);
                l.plan += if isolated { 1024 } else { 512 };
                size = size.saturating_add(node.clip.as_deref().map_or(0, shape));
                size = size.saturating_add(node.id.as_ref().map_or(0, |id| id.len()));
                match &node.kind {
                    NodeKind::Vector(layer) => {
                        l.effects = true;
                        size = size.saturating_add(layer.bytes);
                    }
                    NodeKind::Group(children) => {
                        size = size.saturating_add(walk(children, nested, l))
                    }
                    NodeKind::Draw {
                        geometry,
                        fill,
                        stroke,
                        ..
                    } => {
                        size = size.saturating_add(shape(geometry));
                        size = size.saturating_add(fill.as_ref().map_or(0, brush));
                        if let Some(s) = stroke {
                            size = size
                                .saturating_add(size_of_val(s.dash.as_ref()))
                                .saturating_add(brush(&s.paint));
                        }
                    }
                }
            }
            size
        }
        let mut layout = Layout::default();
        let bytes = walk(&scene.nodes, 0, &mut layout).saturating_add(size_of::<Self>());
        let count = layout.count;
        // Publish the worst-case weight before any worker can build the index.
        // Direct traversal is cheaper for small scenes. A zero budget also
        // disables indexing for pre-culled views and reference observations.
        let estimate =
            raster::SpatialIndex::estimated_bytes(count).saturating_add(2 * size_of::<usize>());
        let index_bytes = if count >= 256 && estimate <= cache_budget.saturating_sub(bytes) {
            estimate
        } else {
            0
        };
        Self {
            projection: Projection::Full(scene),
            bytes: bytes + index_bytes,
            effects: layout.effects.then(Mutex::default),
            layout,
            index_bytes,
            index: Mutex::new(None),
        }
    }

    fn plan(
        &self,
        spec: &FrameSpec,
        cancel: &CancelToken,
        stats: &mut Stats,
    ) -> Result<raster::FrameIr<'_>> {
        cancel.check()?;
        let [w, h] = spec.viewport_px;
        let region = spec.region()?;
        let [l, t, r, b] = raster::cell_bounds(region);
        let direct =
            || raster::FrameIr::from_validated(self.scene(), spec.viewport_px, region, cancel);
        if self.index_bytes == 0 || (l == 0 && t == 0 && r >= w && b >= h) {
            return direct();
        }
        // Serialize cold builds for this scene only. Readers release the lock
        // before planning or rasterizing their independent regions.
        let mut slot = self.index.lock().unwrap();
        cancel.check()?;
        if let Some(current) = &*slot {
            if current.viewport == spec.viewport_px {
                let index = current.clone();
                drop(slot);
                stats.add("spatial_index_hits", 1);
                return index.plan(self.scene(), spec, cancel, stats);
            }
            // Keep at most one resident viewport, including in-flight readers.
            if Arc::strong_count(current) != 1 {
                drop(slot);
                return direct();
            }
            *slot = None;
        }
        let index = match raster::SpatialIndex::build(self.scene(), spec.viewport_px, cancel) {
            Ok(index) => Arc::new(index),
            Err(e) if e.code == "E_MEMORY_BUDGET" => {
                drop(slot);
                return direct();
            }
            Err(e) => return Err(e),
        };
        debug_assert!(index.bytes() <= self.index_bytes);
        *slot = Some(index.clone());
        drop(slot);
        stats.add("spatial_index_builds", 1);
        stats.add("spatial_index_bytes", index.bytes() as u64);
        index.plan(self.scene(), spec, cancel, stats)
    }

    fn pixels(
        &self,
        spec: &FrameSpec,
        cache: &raster::RenderCache,
        cancel: &CancelToken,
        stats: &mut Stats,
    ) -> Result<Frame> {
        let scene = self.scene();
        let region = spec.region()?;
        let indexed = || {
            self.index
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|p| p.viewport == spec.viewport_px)
        };
        if spec.roi_px.is_some()
            && self.index_bytes > 0
            && (self.layout.columns == 0 || scene.nodes.columns().is_some() && indexed())
        {
            // Inspecting a sibling crop cannot invalidate completed pixels.
            if let Some(frame) =
                raster::cached_columns(scene, spec.viewport_px, region, cache, cancel, stats)?
            {
                return Ok(frame);
            }
            return self
                .plan(spec, cancel, stats)?
                .rasterize(cache, cancel, stats);
        }
        raster::FrameIr::render_validated(scene, spec.viewport_px, region, cache, cancel, stats)
    }

    /// The LRU precharges a potential full object view. Jobs consuming
    /// numeric columns directly only need the leased storage and frame index.
    pub fn queued_bytes(&self) -> usize {
        self.bytes - self.layout.deferred
    }
    pub fn streamed(&self) -> bool {
        self.layout.columns > 0
    }

    pub fn reservation(&self, query: &Query, reference: bool) -> usize {
        let mut resident = self.bytes;
        let materialized = self.layout.plan + self.layout.columns * 1024;
        let workspace = match query {
            Query::Object(..) => 0,
            Query::Inspect(_) => materialized,
            Query::Svg(_) => (self.bytes - self.index_bytes).saturating_mul(4),
            _ => {
                let [w, h] = query.spec().unwrap().viewport_px;
                // Each active pass, one root buffer and a conversion buffer.
                let surfaces =
                    (self.layout.depth + 2) * 4 * w.min(256) as usize * h.min(256) as usize;
                let extra = self.effects.as_ref().map_or(0, |slot| {
                    let mut entry = slot.lock().unwrap();
                    if entry.viewport != [w, h] {
                        entry.bytes =
                            raster::vector_scratch(self.scene(), [w, h]).unwrap_or(usize::MAX);
                        entry.viewport = [w, h];
                    }
                    entry.bytes
                });
                let spec = query.spec().unwrap();
                let plan = if self.streamed() && !reference {
                    let workspace =
                        raster::column_workspace(self.layout.count, spec.region().unwrap())
                            + (self.layout.count - self.layout.columns) * 1536;
                    if spec.roi_px.is_none() || self.index_bytes == 0 {
                        resident = self.queued_bytes();
                        workspace
                    } else {
                        // A parallel inspection can publish an index before
                        // rasterization. Budget the more expensive plan.
                        workspace.max(materialized)
                    }
                } else {
                    materialized
                };
                plan.saturating_add(surfaces).saturating_add(extra)
            }
        };
        resident
            .saturating_add(workspace)
            .saturating_add(query.scratch_bytes(reference))
    }
}

impl Product {
    pub(super) fn weight(&self) -> usize {
        size_of_val(self)
            + match self {
                Self::Frame(frame) => frame.pixels.len(),
                Self::Inspect(items) => items
                    .iter()
                    .fold(size_of_val(items.as_ref()), |size, item| {
                        size.saturating_add(item.id.as_ref().map_or(0, |id| id.len()))
                    }),
                Self::Png(bytes) | Self::Svg(bytes) | Self::Wav(bytes) => bytes.len(),
                Self::Verified(_) => 0,
                // Include the bounded expectation and the identity in the key.
                Self::Object(evidence) => {
                    16384 + evidence["object"]["id"].as_str().map_or(0, str::len)
                }
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn optional_index_is_precharged_and_cancelled_builds_are_not_published() {
        let node = crate::scene::Node {
            id: None,
            origin: 40,
            transform: crate::scene::IDENTITY,
            opacity: 1.,
            clip: None,
            kind: NodeKind::Draw {
                geometry: Arc::new(Geometry::Rect(502., 2., 4., 4.)),
                fill: Some(Paint::Solid([18, 52, 86, 255])),
                stroke: None,
                even_odd: false,
            },
        };
        let scene = Scene {
            size: [512., 64.],
            nodes: vec![node; 300].into(),
        };
        let frozen = Frozen::new(scene.clone(), usize::MAX);
        assert!(frozen.index_bytes > 0);
        let limited = Frozen::new(scene, frozen.bytes - 1);
        assert_eq!(limited.index_bytes, 0);
        assert_eq!(limited.bytes + frozen.index_bytes, frozen.bytes);
        let spec = FrameSpec {
            at: Time::default(),
            viewport_px: [512, 64],
            roi_px: Some([10, 10, 1, 1]),
        };
        let checks = AtomicUsize::new(0);
        let cancelled = CancelToken::new(move || checks.fetch_add(1, Ordering::Relaxed) == 9);
        let mut stats = Stats::default();
        assert_eq!(
            frozen
                .plan(&spec, &cancelled, &mut stats)
                .err()
                .unwrap()
                .code,
            "E_CANCELLED"
        );
        assert!(frozen.index.lock().unwrap().is_none());
        assert!(limited
            .plan(&spec, &CancelToken::default(), &mut stats)
            .unwrap()
            .candidates()
            .is_empty());
        assert!(!stats.0.contains_key("spatial_index_builds"));
        assert!(frozen
            .plan(&spec, &CancelToken::default(), &mut stats)
            .unwrap()
            .candidates()
            .is_empty());
        assert_eq!(stats.0["spatial_index_builds"], 1);
        assert_eq!(stats.0["spatial_nodes_visited"], 0);
        assert!(stats.0["spatial_index_bytes"] <= frozen.index_bytes as u64);
    }
}
