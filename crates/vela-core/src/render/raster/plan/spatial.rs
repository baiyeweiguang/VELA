//! A viewport-specific BVH over draw instances, independent of paint order.
//! Only indices into the immutable scene are retained. One large shape costs
//! one entry regardless of how many cells it covers.
use super::{cell_bounds, place, view, Bounds, FrameIr, PAGE};
use crate::scene::{
    CancelToken, Error, FrameSpec, Node, NodeKind, Result, Scene, Stats, Transform,
};
use std::sync::{Arc, Weak};

// Validated scenes contain at most a million nodes. Number instances in
// preorder, so each group owns a half-open interval [id, end).
const ROOT: u32 = u32::MAX;
struct Path {
    parent: u32,
    slot: u32,
    end: u32,
}

struct Item {
    id: u32,
    bounds: Bounds,
}

impl Item {
    fn center(&self, axis: usize) -> f64 {
        let b = self.bounds.0;
        b[axis] + b[axis + 2] // twice the center, clipped to the viewport
    }
}

/// Immutable index for repeated regions of one materialized scene.
pub struct SpatialIndex {
    nodes: Weak<[Node]>,
    size: [f64; 2],
    pub(crate) viewport: [u32; 2],
    paths: Vec<Path>,
    items: Vec<Item>,
    branches: Vec<Bounds>,
}

// Explicit growth keeps the reservation upper bound independent of Vec's
// growth policy, even for groups sharing the same child slice.
fn push<T>(v: &mut Vec<T>, value: T) -> Result<()> {
    if v.len() == v.capacity() {
        v.try_reserve_exact(v.len().max(1))
            .map_err(allocation_error)?;
    }
    v.push(value);
    Ok(())
}

fn allocation_error(_: std::collections::TryReserveError) -> Error {
    Error::new("E_MEMORY_BUDGET", "Cannot allocate spatial index", 0)
}

fn branch_count(items: usize) -> usize {
    // Complete binary tree with at most PAGE draws per leaf.
    2 * items.div_ceil(PAGE).next_power_of_two() - 1
}

impl SpatialIndex {
    /// Upper bound on retained storage, excluding the separately owned scene.
    /// Count all instances, including groups and repeated children.
    pub fn estimated_bytes(nodes: usize) -> usize {
        let capacity = nodes.checked_next_power_of_two().unwrap_or(usize::MAX);
        size_of::<Self>()
            .saturating_add(capacity.saturating_mul(size_of::<Path>() + size_of::<Item>()))
            .saturating_add(branch_count(nodes).saturating_mul(size_of::<Bounds>()))
    }

    pub fn bytes(&self) -> usize {
        size_of::<Self>()
            + self.paths.capacity() * size_of::<Path>()
            + self.items.capacity() * size_of::<Item>()
            + self.branches.capacity() * size_of::<Bounds>()
    }

    pub fn build(scene: &Scene, viewport: [u32; 2], cancel: &CancelToken) -> Result<Self> {
        cancel.check()?;
        // A legal viewport can be much larger than one output allocation.
        FrameSpec {
            at: Default::default(),
            viewport_px: viewport,
            roi_px: Some([0, 0, 1, 1]),
        }
        .region()?;
        scene.validate()?;
        let mut index = Self {
            nodes: Arc::downgrade(&scene.nodes),
            size: scene.size,
            viewport,
            paths: vec![],
            items: vec![],
            branches: vec![],
        };
        let screen = Bounds::from_rect([0, 0, viewport[0], viewport[1]]);
        index.walk(&scene.nodes, ROOT, view(scene, viewport), screen, cancel)?;
        let n = branch_count(index.items.len());
        index
            .branches
            .try_reserve_exact(n)
            .map_err(allocation_error)?;
        index.branches.resize(n, Bounds::EMPTY);
        partition(&mut index.items, &mut index.branches, cancel)?;
        cancel.check()?;
        Ok(index)
    }

    fn walk(
        &mut self,
        nodes: &[Node],
        parent: u32,
        xf: Transform,
        scope: Bounds,
        cancel: &CancelToken,
    ) -> Result<()> {
        for (slot, node) in nodes.iter().enumerate() {
            cancel.check()?;
            let placed = place(node, xf, scope, scope);
            if matches!(placed, Ok(None)) {
                continue;
            }
            let id = self.paths.len() as u32;
            push(
                &mut self.paths,
                Path {
                    parent,
                    slot: slot as u32,
                    end: id + 1,
                },
            )?;
            match (placed, &node.kind) {
                (Ok(Some((child, bounds))), NodeKind::Group(children)) => {
                    self.walk(children, id, child, bounds, cancel)?;
                    self.paths[id as usize].end = self.paths.len() as u32;
                }
                (Ok(Some((_, bounds))), _) => push(&mut self.items, Item { id, bounds })?,
                // Device arithmetic may overflow inside a clipped group. Only a
                // query reaching that group should observe the error. Replay the
                // node in paint order, letting place() report its exact origin.
                (Err(_), _) => push(&mut self.items, Item { id, bounds: scope })?,
                (Ok(None), _) => unreachable!(),
            }
        }
        Ok(())
    }

    pub fn plan<'a>(
        &self,
        scene: &'a Scene,
        spec: &FrameSpec,
        cancel: &CancelToken,
        stats: &mut Stats,
    ) -> Result<FrameIr<'a>> {
        // The weak handle prevents address reuse and forces copy-on-write on
        // edits. A different scene or scale must go through validation again.
        if spec.viewport_px != self.viewport
            || scene.size != self.size
            || !std::ptr::eq(self.nodes.as_ptr(), Arc::as_ptr(&scene.nodes))
        {
            return FrameIr::plan(scene, spec, cancel);
        }
        cancel.check()?;
        let region = spec.region()?;
        let demand = Bounds(cell_bounds(region).map(f64::from));
        let mut query = Query::default();
        query.visit(&self.items, &self.branches, demand, cancel)?;
        stats.add("spatial_branches_visited", query.branches);
        stats.add("spatial_nodes_visited", query.nodes);
        stats.add("spatial_candidates", query.hits.len() as u64);
        query.hits.sort_unstable();
        cancel.check()?;
        let selection = Selection {
            paths: &self.paths,
            parent: ROOT,
            hits: &query.hits,
        };
        FrameIr::from_selection(scene, self.viewport, region, cancel, Some(selection))
    }
}

// Store the two equal-sized subtrees consecutively. Their item ranges split at
// the median, so no pointers or per-branch offsets are needed during queries.
fn partition(items: &mut [Item], tree: &mut [Bounds], cancel: &CancelToken) -> Result<()> {
    cancel.check()?;
    let (bounds, children) = tree.split_first_mut().unwrap();
    let mut centers = Bounds::EMPTY;
    for item in items.iter() {
        *bounds = bounds.union(item.bounds);
        centers.grow(item.center(0), item.center(1));
    }
    if !children.is_empty() {
        let [x, y, r, b] = centers.0;
        let axis = usize::from(b - y > r - x);
        let mid = items.len() / 2;
        items.select_nth_unstable_by(mid, |a, b| a.center(axis).total_cmp(&b.center(axis)));
        let (left, right) = items.split_at_mut(mid);
        let (a, b) = children.split_at_mut(children.len() / 2);
        partition(left, a, cancel)?;
        partition(right, b, cancel)?;
    }
    Ok(())
}

#[derive(Default)]
struct Query {
    branches: u64,
    nodes: u64,
    hits: Vec<u32>,
}

impl Query {
    fn visit(
        &mut self,
        items: &[Item],
        tree: &[Bounds],
        demand: Bounds,
        cancel: &CancelToken,
    ) -> Result<()> {
        cancel.check()?;
        self.branches += 1;
        let (bounds, children) = tree.split_first().unwrap();
        if !bounds.intersects(demand) {
            return Ok(());
        }
        if children.is_empty() {
            self.nodes += items.len() as u64;
            for item in items {
                if item.bounds.intersects(demand) {
                    push(&mut self.hits, item.id)?;
                }
            }
        } else {
            let (left, right) = items.split_at(items.len() / 2);
            let (a, b) = children.split_at(children.len() / 2);
            self.visit(left, a, demand, cancel)?;
            self.visit(right, b, demand, cancel)?;
        }
        Ok(())
    }
}

pub(super) struct Selection<'a> {
    paths: &'a [Path],
    parent: u32,
    hits: &'a [u32],
}

// Reconstruct only the paths to hit leaves. Each selected group is replayed
// once with all its matching descendants, preserving clip and isolation.
pub(super) fn children<'a, 's>(
    nodes: &'a [Node],
    mut selection: Option<Selection<'s>>,
) -> impl Iterator<Item = (&'a Node, Option<Selection<'s>>)> {
    let mut all = nodes.iter();
    std::iter::from_fn(move || {
        let Some(s) = &mut selection else {
            return all.next().map(|node| (node, None));
        };
        let mut id = *s.hits.first()?;
        while s.paths[id as usize].parent != s.parent {
            id = s.paths[id as usize].parent;
        }
        let path = &s.paths[id as usize];
        let count = if id == s.hits[0] {
            1
        } else {
            s.hits.partition_point(|&hit| hit < path.end)
        };
        let (hits, rest) = s.hits.split_at(count);
        s.hits = rest;
        Some((
            &nodes[path.slot as usize],
            Some(Selection {
                paths: s.paths,
                parent: id,
                hits,
            }),
        ))
    })
}
