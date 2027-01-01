//! Retain device-space coverage and pixels across related Frame IR observations.
//! Leaves are in painter order. An edit changes a leaf and its ancestor bounds,
//! never the order of siblings. The previous snapshot is a lease, not a history
//! requirement: eviction, a branch or an unrelated viewport can always rebuild.
use super::{place, view, Bounds, Draw, DrawKey, Fill, Layer, Op, Pass, Shape};
use crate::{
    raster::{
        cache::{Block, Key, RenderCache},
        cell_bounds, copy_region,
        cpu::Backend,
        CELL,
    },
    scene::{
        columns::Fragment, CancelToken, Columns, Error, Frame, NodeKind, Result, Scene, SceneNodes,
        Stats, Transform,
    },
};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc};

// A branch indexes a short consecutive span of paint order. Refit never
// retains VM inputs, shape objects or source positions in the frame cache.
const SPAN: usize = 16;

#[derive(Clone, Copy, PartialEq)]
enum Coverage {
    Exact(Fill),
    General(Bounds),
}

impl Coverage {
    const EMPTY: Self = Self::General(Bounds::EMPTY);

    fn bounds(self) -> Bounds {
        match self {
            Self::Exact(f) => Bounds(f.edges.map(f64::from)),
            Self::General(b) => b,
        }
    }

    fn damage(self) -> Bounds {
        match self {
            Self::General(bounds) if bounds != Bounds::EMPTY => {
                let [l, t, r, b] = bounds.0.map(|v| v / f64::from(CELL));
                Bounds([l.floor(), t.floor(), r.ceil(), b.ceil()].map(|v| v * f64::from(CELL)))
            }
            _ => self.bounds(),
        }
    }
}

pub(in crate::render::raster) struct Snapshot {
    stamps: Vec<Stamp>,
    tree: Vec<Bounds>,
    rows: Vec<Coverage>,
    pixels: Arc<[u8]>,
}

fn span(base: usize, n: usize, i: usize) -> std::ops::Range<usize> {
    let start = (i - base) * SPAN;
    start..(start + SPAN).min(n)
}

impl Snapshot {
    pub(in crate::render::raster) fn bytes(&self) -> usize {
        size_of::<Self>()
            + self.pixels.len()
            + self.stamps.capacity() * size_of::<Stamp>()
            + self.tree.capacity() * size_of::<Bounds>()
            + self.rows.capacity() * size_of::<Coverage>()
    }

    fn empty(n: usize, len: usize) -> Self {
        Self {
            stamps: Vec::new(),
            tree: vec![Bounds::EMPTY; n.div_ceil(SPAN).next_power_of_two() * 2],
            rows: vec![Coverage::EMPTY; n],
            pixels: std::iter::repeat_n(0, len).collect(),
        }
    }

    fn refit(&mut self, i: usize) {
        self.tree[i] = if i < self.tree.len() / 2 {
            self.tree[2 * i].union(self.tree[2 * i + 1])
        } else {
            span(self.tree.len() / 2, self.rows.len(), i)
                .fold(Bounds::EMPTY, |b, j| b.union(self.rows[j].bounds()))
        };
    }
}

fn key(size: [f64; 2], viewport: [u32; 2], region: [u32; 4], id: u64) -> Key {
    let mut h = Sha256::new_with_prefix(b"vela/frame/columns/1");
    h.update(id.to_le_bytes());
    for v in size {
        h.update(v.to_le_bytes());
    }
    for v in viewport.into_iter().chain(region) {
        h.update(v.to_le_bytes());
    }
    h.finalize().into()
}

// Retained rows and independent numeric runs share one ordered coverage
// tree. A nonlocal compositing scope occupies a single indivisible row.
enum Source<'a> {
    Columns(&'a Columns, Transform),
    Exact(&'a [Op<'a>]),
    Runs(Vec<Run<'a>>),
}
struct Run<'a> {
    first: usize,
    input: Input<'a>,
}
enum Input<'a> {
    Columns(&'a Columns, Transform),
    Scope(Pass<'a>, Key),
}
#[derive(PartialEq)]
enum Stamp {
    Columns(usize, u64, [u64; 6]),
    Scope(usize, Key),
}
impl<'a> Run<'a> {
    fn collect(
        nodes: &'a SceneNodes,
        xf: Transform,
        viewport: [u32; 2],
        demand: Bounds,
        cancel: &CancelToken,
        runs: &mut Vec<Self>,
        len: &mut usize,
    ) -> Result<()> {
        let [w, h] = viewport;
        let screen = Bounds::from_rect([0, 0, w, h]);
        for part in nodes.fragments() {
            cancel.check()?;
            match part {
                Fragment::Columns(c) => {
                    runs.push(Run {
                        first: *len,
                        input: Input::Columns(c, xf),
                    });
                    *len += c.len();
                }
                Fragment::Nodes(items) => {
                    for item in items {
                        if let NodeKind::Group(children) = &item.kind {
                            if item.clip.is_none() && item.opacity == 1. {
                                if let Some((child, _)) = place(item, xf, screen, demand)? {
                                    Self::collect(
                                        children, child, viewport, demand, cancel, runs, len,
                                    )?;
                                }
                                continue;
                            }
                        }
                        let mut pass = Pass::empty();
                        pass.commands.reserve_exact(1);
                        pass.pages.reserve_exact(1);
                        pass.append(
                            std::slice::from_ref(item),
                            (xf, None),
                            screen,
                            demand,
                            cancel,
                            None,
                        )?;
                        pass.check(viewport)?;
                        // Retain a slot even when an element moves offscreen, so
                        // following column ranges keep their row numbers.
                        let mut ops = Vec::new();
                        pass.gather(screen, false, &mut ops, &mut 0);
                        let key = super::keys::tile(viewport, [0, 0, w, h], &ops);
                        runs.push(Run {
                            first: *len,
                            input: Input::Scope(pass, key),
                        });
                        *len += 1;
                    }
                }
            }
        }
        Ok(())
    }
}
impl<'a> Source<'a> {
    #[inline]
    fn input(&self, i: usize) -> (usize, &Input<'a>) {
        let Self::Runs(runs) = self else {
            unreachable!()
        };
        let run = &runs[runs.partition_point(|r| r.first <= i) - 1];
        (i - run.first, &run.input)
    }
    // A storage lease does not establish identity. Verify every range
    // against its previous ordered stamp before accepting a row delta.
    fn reconcile(&self, frame: &mut Snapshot, cold: bool) -> Vec<usize> {
        let Self::Runs(runs) = self else {
            return Vec::new();
        };
        let mut changed = Vec::new();
        let mut stamps = Vec::with_capacity(runs.len());
        for (j, run) in runs.iter().enumerate() {
            let at = run.first;
            let old = frame.stamps.get(j);
            match &run.input {
                Input::Columns(c, xf) => {
                    let key = |id| Stamp::Columns(at, id, xf.map(f64::to_bits));
                    let current = key(c.id());
                    if !cold && old != Some(&current) {
                        if c.parent().is_some_and(|id| old == Some(&key(id))) {
                            changed.extend(c.changes().iter().map(|i| at + i));
                        } else {
                            changed.extend(at..at + c.len());
                        }
                    }
                    stamps.push(current);
                }
                Input::Scope(_, hash) => {
                    let current = Stamp::Scope(at, *hash);
                    if !cold && old != Some(&current) {
                        changed.push(at);
                    }
                    stamps.push(current);
                }
            }
        }
        frame.stamps = stamps;
        changed
    }
}
struct Grid<'a> {
    source: Source<'a>,
    region: [u32; 4],
}

impl Grid<'_> {
    // Use exact integer footprints only when the same CPU coverage proof
    // succeeds as in the ordinary display list. Otherwise preserve the
    // reference rasterizer's complete global cell, including AA and strokes.
    fn coverage(&self, i: usize) -> Result<Coverage> {
        let screen = Bounds::from_rect(self.region);
        let (columns, xf, i) = match self.source {
            Source::Columns(c, xf) => (c, xf, i),
            Source::Runs(_) => match self.source.input(i) {
                (j, Input::Columns(c, xf)) => (*c, *xf, j),
                (_, Input::Scope(pass, _)) => {
                    if !pass.bounds.intersects(screen) {
                        return Ok(Coverage::EMPTY);
                    }
                    if let [super::Command::Draw(d)] = pass.commands.as_slice() {
                        if let DrawKey::Rect(fill) = d.key {
                            return Ok(Coverage::Exact(fill));
                        }
                    }
                    return Ok(Coverage::General(pass.bounds.clipped(screen)));
                }
            },
            Source::Exact(ops) => {
                let Op::Draw(d) = ops[i] else { unreachable!() };
                let DrawKey::Rect(f) = d.key else {
                    unreachable!()
                };
                let exact = Coverage::Exact(f);
                return Ok(if exact.bounds().intersects(screen) {
                    exact
                } else {
                    Coverage::EMPTY
                });
            }
        };
        let (origin, geometry, fill, stroke, opacity) = columns.draw(i);
        let stroke = stroke.as_ref().filter(|s| s.width > 0.);
        let [a, b, c, d, _, _] = xf;
        if !(a * d - b * c).is_finite() {
            return Err(Error::new(
                "E_NUMERIC",
                "Non-finite device transform",
                origin,
            ));
        }
        if opacity == 0. || a * d == b * c || (fill.is_none() && stroke.is_none()) {
            return Ok(Coverage::EMPTY);
        }
        let shape = Shape::new(&geometry, xf, origin);
        let aligned = if opacity == 1. {
            Fill::aligned(&shape, fill.as_ref(), stroke)
        } else {
            None
        };
        let coverage = match aligned {
            Some(f) => Coverage::Exact(f),
            None => {
                Coverage::General(Shape::bounds(&geometry, xf, origin, stroke)?.clipped(screen))
            }
        };
        Ok(if coverage.bounds().intersects(screen) {
            coverage
        } else {
            Coverage::EMPTY
        })
    }

    fn update(
        &self,
        frame: &mut Snapshot,
        cold: bool,
        cancel: &CancelToken,
        stats: &mut Stats,
    ) -> Result<Damage> {
        let base = frame.tree.len() / 2;
        let screen = Bounds::from_rect(self.region);
        let mixed = self.source.reconcile(frame, cold);
        let changes = match self.source {
            Source::Runs(_) if !cold => Some(mixed.as_slice()),
            Source::Columns(c, _) if !cold => Some(c.changes()),
            _ => None,
        };
        let n = frame.rows.len();
        // For dense inputs a linear bottom-up refit is cheaper than walking
        // all individual paths. Unchanged leaf coverage is still shared.
        let count = changes.map_or(n, <[usize]>::len);
        let linear = count * (base.ilog2() as usize + 1) >= n;
        let mut damage = Damage {
            whole: cold,
            ..Default::default()
        };
        // A dense refit can still affect only a small part of the screen.
        // Accumulate its envelope once, avoiding a cell lookup per changed row.
        let mut extent = Bounds::EMPTY;
        let mut refit = cold;
        stats.add("frame_rows_updated", count as u64);
        for j in 0..count {
            if j.is_multiple_of(256) {
                cancel.check()?;
            }
            let i = changes.map_or(j, |rows| rows[j]);
            let new = self.coverage(i)?;
            let old = std::mem::replace(&mut frame.rows[i], new);
            if cold || (old == new && (new == Coverage::EMPTY || matches!(new, Coverage::Exact(_))))
            {
                continue;
            }
            if linear {
                extent = extent.union(old.damage()).union(new.damage());
                refit |= old.bounds() != new.bounds();
                continue;
            }
            damage.include(old.damage(), screen);
            damage.include(new.damage(), screen);
            if old.bounds() != new.bounds() {
                let mut node = base + i / SPAN;
                while node != 0 {
                    let prior = frame.tree[node];
                    frame.refit(node);
                    if prior == frame.tree[node] {
                        break;
                    }
                    node /= 2;
                }
            }
        }
        damage.include(extent, screen);
        if refit {
            for i in (1..base + n.div_ceil(SPAN)).rev() {
                if i.is_multiple_of(1024) {
                    cancel.check()?;
                }
                frame.refit(i);
            }
        }
        Ok(damage)
    }

    /// Stream only intersecting rows into the common ordered command
    /// interpreter. Only the selected row numbers occupy scratch space.
    fn cell(
        &self,
        tile: [u32; 4],
        backend: &mut Backend<'_>,
        slots: &[usize],
        rows: &[Coverage],
    ) -> Result<tiny_skia::Pixmap> {
        let mut surface = tiny_skia::Pixmap::new(tile[2], tile[3])
            .ok_or_else(|| Error::new("E_MEMORY_BUDGET", "Cannot allocate render pass", 0))?;
        let mut layer_buffer = None;
        for &i in slots {
            let (columns, xf, j) = match self.source {
                Source::Columns(c, xf) => (c, xf, i),
                Source::Runs(_) => match self.source.input(i) {
                    (j, Input::Columns(c, xf)) => (*c, *xf, j),
                    (_, Input::Scope(pass, _)) => {
                        let mut ops = vec![];
                        pass.gather(Bounds::from_rect(tile), true, &mut ops, &mut 0);
                        backend.paint_into(&mut surface, tile, &ops)?;
                        continue;
                    }
                },
                Source::Exact(_) => unreachable!(),
            };
            let (origin, geometry, fill, stroke, opacity) = columns.draw(j);
            let draw = Draw::new(
                None,
                Shape::new(&geometry, xf, origin),
                rows[i].bounds(),
                fill.as_ref(),
                stroke.as_ref(),
                false,
            );
            if opacity < 1. {
                let layer = Layer {
                    opacity,
                    clip: None,
                };
                backend.paint_layers(
                    &mut surface,
                    tile,
                    &[Op::Begin(&layer, 1), Op::Draw(&draw), Op::End],
                    &mut layer_buffer,
                )?;
            } else {
                backend.paint_into(&mut surface, tile, &[Op::Draw(&draw)])?;
            }
        }
        Ok(surface)
    }
}

/// A sparse change list is folded into at most one request per device cell.
/// The union is local to a single cell, never a viewport-wide box spanning
/// unrelated objects. A list covering the viewport turns into one full pass.
#[derive(Default)]
struct Damage {
    cells: BTreeMap<(u32, u32), Bounds>,
    whole: bool,
}

impl Damage {
    fn include(&mut self, area: Bounds, screen: Bounds) {
        if area == Bounds::EMPTY || self.whole {
            return;
        }
        let area = area.clipped(screen);
        if area == screen {
            self.whole = true;
            self.cells.clear();
            return;
        }
        let [l, t, r, b] = area.0.map(|v| v as u32);
        for y in t / CELL..b.div_ceil(CELL) {
            for x in l / CELL..r.div_ceil(CELL) {
                let clip = area.clipped(Bounds::from_rect([x * CELL, y * CELL, CELL, CELL]));
                self.cells
                    .entry((y, x))
                    .and_modify(|b| *b = b.union(clip))
                    .or_insert(clip);
            }
        }
    }
}

#[derive(Default)]
struct Selection {
    branches: u64,
    visited: u64,
    slots: Vec<usize>,
}
impl Selection {
    fn visit(
        &mut self,
        tree: &[Bounds],
        rows: &[Coverage],
        i: usize,
        area: Bounds,
        cancel: &CancelToken,
    ) -> Result<()> {
        self.branches += 1;
        if self.branches.is_multiple_of(1024) {
            cancel.check()?;
        }
        if !tree[i].intersects(area) {
            return Ok(());
        }
        if i >= tree.len() / 2 {
            for j in span(tree.len() / 2, rows.len(), i) {
                self.visited += 1;
                if rows[j].bounds().intersects(area) {
                    self.slots.push(j);
                }
            }
        } else {
            self.visit(tree, rows, i * 2, area, cancel)?;
            self.visit(tree, rows, i * 2 + 1, area, cancel)?;
        }
        Ok(())
    }
}

/// Conservative bound for tree, coverage data, selected row indices and
/// at most one damage region per tile. Pixel storage is reserved separately.
pub(crate) fn workspace(rows: usize, region: [u32; 4]) -> usize {
    let [l, t, r, b] = cell_bounds(region);
    let cells = ((r - l) / CELL * ((b - t) / CELL)) as usize;
    size_of::<Bounds>() * 2 * rows.div_ceil(SPAN).next_power_of_two()
        + size_of::<usize>() * rows.next_power_of_two()
        + size_of::<Coverage>() * rows
        + cells * 160
        + 512
}

fn repaint(
    frame: &mut Snapshot,
    grid: &Grid<'_>,
    damage: Damage,
    cold: bool,
    backend: &mut Backend<'_>,
) -> Result<()> {
    let [w, h] = backend.viewport;
    let [l, t, r, b] = cell_bounds(grid.region);
    let cells = u64::from((r - l) / CELL * ((b - t) / CELL));
    let changed = if damage.whole {
        cells
    } else {
        damage.cells.len() as u64
    };
    backend.stats.add("tile_hits", cells - changed);
    backend.stats.add("tile_draws", changed);
    if !cold {
        backend.stats.add("tile_updates", changed);
    }
    let mut hits = Selection::default();

    let mut drawn = 0u64;
    let mut pixels = 0u64;
    if changed != 0 {
        if Arc::strong_count(&frame.pixels) > 1 || Arc::weak_count(&frame.pixels) != 0 {
            backend
                .stats
                .add("frame_copy_bytes", frame.pixels.len() as u64);
        }
        let bytes = Arc::make_mut(&mut frame.pixels);
        let mut paint = |y: u32, x: u32, area: Bounds| -> Result<()> {
            backend.cancel.check()?;
            hits.slots.clear();
            hits.visit(&frame.tree, &frame.rows, 1, area, backend.cancel)?;

            if hits
                .slots
                .iter()
                .all(|&i| matches!(frame.rows[i], Coverage::Exact(_)))
            {
                let edges = area.0.map(|v| v as i32);
                if !cold {
                    Fill {
                        edges,
                        color: [0; 4],
                    }
                    .paint(bytes, grid.region, edges);
                }
                for (j, &i) in hits.slots.iter().enumerate() {
                    if j.is_multiple_of(256) {
                        backend.cancel.check()?;
                    }
                    let Coverage::Exact(fill) = frame.rows[i] else {
                        unreachable!()
                    };
                    drawn += u64::from(fill.paint(bytes, grid.region, edges));
                }
                let [l, t, r, b] = edges;
                pixels += ((r - l) as u64) * ((b - t) as u64);
            } else {
                // A vector edge or blend crossing the damage rectangle must
                // see the exact same antialias grid as a cold observation.
                let tile = [x, y, CELL.min(w - x), CELL.min(h - y)];
                let cell = Bounds::from_rect(tile);
                if area != cell {
                    hits.slots.clear();
                    hits.visit(&frame.tree, &frame.rows, 1, cell, backend.cancel)?;
                }
                let surface = grid.cell(tile, backend, &hits.slots, &frame.rows)?;
                copy_region(surface.data(), tile, bytes, grid.region);
                pixels += u64::from(tile[2] * tile[3]);
            }
            Ok(())
        };
        if damage.whole {
            for y in (t..b).step_by(CELL as usize) {
                for x in (l..r).step_by(CELL as usize) {
                    paint(
                        y,
                        x,
                        Bounds::from_rect([x, y, CELL.min(w - x), CELL.min(h - y)])
                            .clipped(Bounds::from_rect(grid.region)),
                    )?;
                }
            }
        } else {
            for ((row, col), area) in damage.cells {
                paint(row * CELL, col * CELL, area)?;
            }
        }
    }
    backend.stats.add("frame_branches_visited", hits.branches);
    // Materialized passes already accounted for visits when they gathered
    // their draw list. Columns have no intermediate list to charge.
    if !matches!(grid.source, Source::Exact(..)) {
        backend.stats.add("ops_considered", hits.visited);
    }
    backend.stats.add("ops_drawn", drawn);
    backend.stats.add("computed_pixels", pixels);
    Ok(())
}

fn execute(
    grid: Grid<'_>,
    n: usize,
    target: Key,
    parent: Option<Key>,
    backend: &mut Backend<'_>,
) -> Result<Arc<[u8]>> {
    // Taking transfers the previous index to one writer. No lock is held
    // during rendering; snapshots still in use retain immutable pixels.
    let prior = parent.and_then(|key| match backend.cache.take(&key) {
        Some(Block::Frame(f)) => Arc::try_unwrap(f).ok().filter(|f| f.rows.len() == n),
        _ => None,
    });
    let cold = prior.is_none();
    let [_, _, w, h] = grid.region;
    let mut frame = prior.unwrap_or_else(|| Snapshot::empty(n, w as usize * h as usize * 4));
    let damage = grid.update(&mut frame, cold, backend.cancel, backend.stats)?;
    repaint(&mut frame, &grid, damage, cold, backend)?;
    backend.cancel.check()?;
    let out = frame.pixels.clone();
    backend.cache.put(target, Block::Frame(Arc::new(frame)));
    Ok(out)
}

pub(in crate::render::raster) fn tile(
    backend: &mut Backend<'_>,
    region: [u32; 4],
    ops: &[Op<'_>],
) -> Result<Option<Arc<[u8]>>> {
    for (i, op) in ops.iter().enumerate() {
        if i.is_multiple_of(256) {
            backend.cancel.check()?;
        }
        if !matches!(op, Op::Draw(d) if matches!(d.key,DrawKey::Rect(_))) {
            return Ok(None);
        }
    }
    // The key only leases storage. Every row is compared before reuse.
    let target = key([0.; 2], backend.viewport, region, 0);
    let grid = Grid {
        source: Source::Exact(ops),
        region,
    };
    execute(grid, ops.len(), target, Some(target), backend).map(Some)
}

pub(crate) fn cached_columns(
    scene: &Scene,
    viewport: [u32; 2],
    region: [u32; 4],
    cache: &RenderCache,
    cancel: &CancelToken,
    stats: &mut Stats,
) -> Result<Option<Frame>> {
    let Some(columns) = scene.nodes.columns() else {
        return Ok(None);
    };
    cancel.check()?;
    let [_, _, w, h] = region;
    let full = [0, 0, viewport[0], viewport[1]];
    for candidate in [region, full]
        .into_iter()
        .take(1 + usize::from(region != full))
    {
        let lookup = key(scene.size, viewport, candidate, columns.id());
        let Some(Block::Frame(frame)) = cache.get(&lookup) else {
            continue;
        };
        stats.add("requested_pixels", u64::from(w) * u64::from(h));
        let [l, t, r, b] = cell_bounds(region);
        stats.add("tile_hits", u64::from((r - l) / CELL * ((b - t) / CELL)));
        for k in [
            "ops_considered",
            "ops_drawn",
            "computed_pixels",
            "tile_draws",
            "frame_rows_updated",
            "frame_branches_visited",
        ] {
            stats.add(k, 0);
        }
        if region == candidate {
            return Ok(Some(Frame::from_region(region, frame.pixels.clone())));
        }
        let mut crop = vec![0; w as usize * h as usize * 4];
        copy_region(&frame.pixels, full, &mut crop, region);
        cancel.check()?;
        return Ok(Some(Frame::from_region(region, crop)));
    }

    Ok(None)
}

pub(in crate::render::raster) fn render(
    scene: &Scene,
    viewport: [u32; 2],
    region: [u32; 4],
    cache: &RenderCache,
    cancel: &CancelToken,
    stats: &mut Stats,
) -> Result<Frame> {
    cancel.check()?;
    let [_, _, w, h] = region;
    let xf = view(scene, viewport);
    let (source, n, target, parent) = if let Some(columns) = scene.nodes.columns() {
        if let Some(frame) = cached_columns(scene, viewport, region, cache, cancel, stats)? {
            return Ok(frame);
        }
        let target = key(scene.size, viewport, region, columns.id());
        let parent = columns
            .parent()
            .map(|id| key(scene.size, viewport, region, id));
        (Source::Columns(columns, xf), columns.len(), target, parent)
    } else {
        let mut runs = Vec::new();
        let mut n = 0;
        Run::collect(
            &scene.nodes,
            xf,
            viewport,
            Bounds(cell_bounds(region).map(f64::from)),
            cancel,
            &mut runs,
            &mut n,
        )?;
        let target = key(scene.size, viewport, region, 0);
        (Source::Runs(runs), n, target, Some(target))
    };
    stats.add("requested_pixels", u64::from(w) * u64::from(h));
    let grid = Grid { source, region };
    let mut backend = Backend {
        cache,
        cancel,
        stats,
        viewport,
        optimized: true,
    };
    execute(grid, n, target, parent, &mut backend).map(|pixels| Frame::from_region(region, pixels))
}
