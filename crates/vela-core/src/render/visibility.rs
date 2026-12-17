//! Screen-space occlusion. Larger z is closer: reciprocal depth for
//! perspective and negative depth for an orthographic projection.
use super::*;
use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::HashMap;

const AREA_FLOOR: f64 = 1e-12;
const DEPTH_EPSILON: f64 = 1e-10;
// Suppress numerical slivers only in provenance. They still affect clipping.
const TRACE_AREA: f64 = 1e-7;

fn overlaps(a: Bounds, b: Bounds) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

/// Twice the signed area, using a compensated sum of triangle cross products.
fn area(points: &[V3], budget: &mut Budget, at: SourceId) -> Res<f64> {
    if points.len() < 3 {
        return Ok(0.0);
    }
    let origin = points[0];
    let mut total = 0.0;
    let mut error = 0.0;
    for pair in points.windows(2) {
        budget.poll(at)?;
        let value = cross(sub(pair[0], origin), sub(pair[1], origin))[2];
        let next = total + value;
        {
            error += if total.abs() >= value.abs() {
                (total - next) + value
            } else {
                (value - next) + total
            };
        }
        total = next;
    }
    if error != 0.0 && error.is_finite() {
        return Ok(total + error);
    }
    Ok(total)
}

fn bounds(points: &[V3], budget: &mut Budget, at: SourceId) -> Res<Bounds> {
    let [x, y, _] = *points
        .first()
        .ok_or_else(|| Failure::internal(at, "bounds of an empty polygon"))?;
    let mut result = [x, y, x, y];
    for p in &points[1..] {
        budget.poll(at)?;
        result[0] = result[0].min(p[0]);
        result[1] = result[1].min(p[1]);
        result[2] = result[2].max(p[0]);
        result[3] = result[3].max(p[1]);
    }
    Ok(result)
}

// Keep comparison order consistent even if a poll reports an exception.
// The original error is propagated immediately after the sort.
fn sort_by<T>(
    items: &mut [T],
    budget: &mut Budget,
    at: SourceId,
    compare: impl Fn(&T, &T) -> Ordering,
) -> Res<()> {
    let mut status = Ok(());
    items.sort_by(|a, b| {
        if status.is_ok() {
            status = budget.poll(at);
        }
        compare(a, b)
    });
    status
}

/// Complement of a union on [0, end]. Reuse the interval storage: each
/// hidden interval can introduce at most one gap before itself.
pub(super) fn uncovered(
    mut spans: Vec<Interval>,
    end: f64,
    budget: &mut Budget,
    at: SourceId,
) -> Res<Vec<Interval>> {
    sort_by(&mut spans, budget, at, |a, b| {
        a.partial_cmp(b).unwrap_or(Ordering::Equal)
    })?;
    let mut start = 0.0;
    let mut count = 0;
    for i in 0..spans.len() {
        budget.poll(at)?;
        let (lo, hi) = spans[i];
        if lo > start {
            spans[count] = (start, lo);
            count += 1;
        }
        start = hi.max(start);
    }
    spans.truncate(count);
    if start < end {
        spans.push((start, end));
    }
    Ok(spans)
}

#[derive(Clone, Copy, Default)]
struct Signs {
    negative: bool,
    positive: bool,
}

impl Signs {
    fn add(&mut self, d: f64) {
        self.negative |= d < 0.0;
        self.positive |= d > 0.0;
    }
}

fn plane_value((n, k): Plane, p: V3) -> f64 {
    dot(n, p) + k
}

pub(super) struct Face {
    pub points: Polygon,
    bounds: Bounds,
    pub edges: Vec<Plane>,
    pub depth: Plane,
    index: usize,
    pub color: Paint,
    pub max_depth: f64,
    pub source: i64,
}

impl Face {
    pub fn create(
        mut points: Polygon,
        index: usize,
        color: Paint,
        budget: &mut Budget,
        at: SourceId,
    ) -> Res<Option<Self>> {
        let size = area(&points, budget, at)?;
        if size.abs() < AREA_FLOOR {
            return Ok(None);
        }
        if size < 0.0 {
            points.reverse();
        }
        let origin = points[0];
        let mut best = [0.0_f64; 3];
        let mut edges = Vec::with_capacity(points.len());
        let mut max_depth = 0.0_f64;
        for (i, &a) in points.iter().enumerate() {
            budget.poll(at)?;
            let b = points[(i + 1) % points.len()];
            max_depth = max_depth.max(a[2].abs());
            let d = sub(b, a);
            if d[0] != 0.0 || d[1] != 0.0 {
                let n = [-d[1], d[0], 0.0];
                edges.push((n, -dot(n, a)));
            }
            let v = cross(sub(a, origin), sub(b, origin));
            if v[2].abs() > best[2].abs() {
                best = v;
            }
        }
        let normal = mul(best, -1.0 / best[2]);
        let depth = (normal, -dot(normal, origin));
        let bounds = bounds(&points, budget, at)?;
        Ok(Some(Self {
            points,
            bounds,
            edges,
            depth,
            index,
            color,
            max_depth,
            source: 0,
        }))
    }

    fn distance(&self, p: V3, tolerance: f64) -> f64 {
        let value = plane_value(self.depth, p);
        if value.abs() <= tolerance {
            0.0
        } else {
            value
        }
    }

    fn covered(&self, a: V3, b: V3, budget: &mut Budget, at: SourceId) -> Res<Option<Interval>> {
        let tolerance = DEPTH_EPSILON * self.max_depth.max(a[2].abs()).max(b[2].abs());
        let u = self.distance(a, tolerance);
        let v = self.distance(b, tolerance);
        if u.max(v) <= 0.0 {
            return Ok(None);
        }
        if let Some((mut lo, mut hi)) = interval(a, b, &self.edges, budget, at)? {
            if u < 0.0 {
                lo = lo.max(u / (u - v));
            }
            if v < 0.0 {
                hi = hi.min(u / (u - v));
            }
            if hi > lo {
                return Ok(Some((lo, hi)));
            }
        }
        Ok(None)
    }

    fn depth_test(
        &self,
        points: &[V3],
        distances: &mut Vec<f64>,
        budget: &mut Budget,
        at: SourceId,
    ) -> Res<Signs> {
        let mut z = self.max_depth;
        for p in points {
            budget.poll(at)?;
            z = z.max(p[2].abs());
        }
        let mut signs = Signs::default();
        distances.clear();
        for &p in points {
            budget.poll(at)?;
            let d = self.distance(p, DEPTH_EPSILON * z);
            signs.add(d);
            distances.push(d);
        }
        Ok(signs)
    }

    // Subtract the part of the subject lying inside this face's projected
    // footprint and behind its depth plane. In coplanar ties the later face
    // wins. Stage fragments until we know the overlap has positive area.
    fn cut(
        &self,
        subject: &[V3],
        index: usize,
        output: &mut Vec<Polygon>,
        distances: &mut Vec<f64>,
        budget: &mut Budget,
        at: SourceId,
    ) -> Res<f64> {
        let in_front = |signs: Signs| !signs.positive && (signs.negative || self.index < index);
        if in_front(self.depth_test(subject, distances, budget, at)?) {
            return Ok(0.0);
        }
        let mut inside = Cow::Borrowed(subject);
        for &plane in &self.edges {
            budget.charge(at, inside.len(), 0)?;
            distances.clear();
            let mut signs = Signs::default();
            for &p in inside.iter() {
                budget.poll(at)?;
                let d = plane_value(plane, p);
                signs.add(d);
                distances.push(d);
            }
            if !signs.positive {
                return Ok(0.0);
            }
            if signs.negative {
                let (inner, outer) = split(&inside, distances, budget, at)?;
                inside = Cow::Owned(inner);
                output.push(outer);
            }
        }
        let signs = self.depth_test(&inside, distances, budget, at)?;
        if in_front(signs) {
            return Ok(0.0);
        }
        if signs.negative {
            let (inner, outer) = split(&inside, distances, budget, at)?;
            inside = Cow::Owned(inner);
            output.push(outer);
        }
        area(&inside, budget, at)
    }

    fn subtract(
        &self,
        subject: Polygon,
        index: usize,
        output: &mut Vec<Polygon>,
        distances: &mut Vec<f64>,
        budget: &mut Budget,
        at: SourceId,
    ) -> Res<bool> {
        budget.charge(at, subject.len() + self.edges.len(), 0)?;
        let first = output.len();
        let removed = self.cut(&subject, index, output, distances, budget, at)?;
        if removed <= AREA_FLOOR {
            // Roll back all cuts, preserving even the original vertex order.
            output.truncate(first);
            output.push(subject);
            return Ok(false);
        }
        // Tiny fragments count toward the allocation even if discarded.
        let mut allocated = 0_usize;
        for fragment in &output[first..] {
            budget.poll(at)?;
            let units = fragment.len() + 1;
            if units > (usize::MAX - allocated) / 96 {
                return Err(Failure::budget(at, "3D operation counter overflow"));
            }
            allocated += units * 96;
        }
        budget.charge(at, output.len() - first, allocated)?;
        let mut dest = first;
        for i in first..output.len() {
            if area(&output[i], budget, at)? > AREA_FLOOR {
                if dest != i {
                    output.swap(dest, i);
                }
                dest += 1;
            }
        }
        output.truncate(dest);
        Ok(removed > TRACE_AREA)
    }
}

struct Node {
    bounds: Bounds,
    begin: usize,
    count: usize,
    skip: usize,
}

struct Item {
    bounds: Bounds,
    index: usize,
}

/// Preorder bounding-volume hierarchy. The skip index jumps past the whole
/// subtree so a query does not need a traversal stack.
pub(super) struct Tree {
    nodes: Vec<Node>,
    items: Vec<Item>,
    at: SourceId,
}

impl Tree {
    // The scene has already paid for building the item tree.
    pub fn new(boxes: &[Bounds], budget: &mut Budget, at: SourceId) -> Res<Self> {
        Self::from_bounds(boxes.iter().copied(), budget, at)
    }

    fn from_bounds(
        boxes: impl ExactSizeIterator<Item = Bounds>,
        budget: &mut Budget,
        at: SourceId,
    ) -> Res<Self> {
        let mut items = Vec::with_capacity(boxes.len());
        for (index, bounds) in boxes.enumerate() {
            budget.poll(at)?;
            items.push(Item { bounds, index });
        }
        let mut nodes = Vec::new();
        Self::build(&mut nodes, &mut items, 0, budget, at)?;
        Ok(Self { nodes, items, at })
    }

    fn build(
        nodes: &mut Vec<Node>,
        items: &mut [Item],
        begin: usize,
        budget: &mut Budget,
        at: SourceId,
    ) -> Res<()> {
        let Some(first) = items.first() else {
            return Ok(());
        };
        let mut bounds = first.bounds;
        for item in &items[1..] {
            budget.poll(at)?;
            bounds[0] = bounds[0].min(item.bounds[0]);
            bounds[1] = bounds[1].min(item.bounds[1]);
            bounds[2] = bounds[2].max(item.bounds[2]);
            bounds[3] = bounds[3].max(item.bounds[3]);
        }
        let node = nodes.len();
        if items.len() <= 8 {
            nodes.push(Node {
                bounds,
                begin,
                count: items.len(),
                skip: node + 1,
            });
            return Ok(());
        }
        nodes.push(Node {
            bounds,
            begin,
            count: 0,
            skip: 0,
        });
        let axis = usize::from(bounds[3] - bounds[1] > bounds[2] - bounds[0]);
        let key = |item: &Item| {
            // Items crossing the near plane can have unbounded boxes.
            let b = item.bounds;
            if b[axis].is_infinite() {
                0.0
            } else {
                b[axis] + b[axis + 2]
            }
        };
        // Stable ties preserve the original occluder order within a leaf.
        sort_by(items, budget, at, |a, b| {
            key(a).partial_cmp(&key(b)).unwrap_or(Ordering::Equal)
        })?;
        let mid = items.len() / 2;
        let (left, right) = items.split_at_mut(mid);
        Self::build(nodes, left, begin, budget, at)?;
        Self::build(nodes, right, begin + mid, budget, at)?;
        nodes[node].skip = nodes.len();
        Ok(())
    }

    fn visit(
        &self,
        bounds: Bounds,
        at: SourceId,
        budget: &mut Budget,
        mut visitor: impl FnMut(usize, &mut Budget) -> Res<bool>,
    ) -> Res<bool> {
        let mut cursor = 0;
        while cursor < self.nodes.len() {
            budget.poll(at)?;
            let node = &self.nodes[cursor];
            cursor += 1;
            if !overlaps(bounds, node.bounds) {
                cursor = node.skip;
                continue;
            }
            for item in &self.items[node.begin..node.begin + node.count] {
                if overlaps(bounds, item.bounds) && !visitor(item.index, budget)? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    pub fn overlaps_other(&self, bounds: Bounds, index: usize, budget: &mut Budget) -> Res<bool> {
        Ok(!self.visit(bounds, self.at, budget, |i, _| Ok(i == index))?)
    }
}

pub(super) struct Segment {
    pub a: V3,
    pub b: V3,
    pub left: i64,
    pub right: i64,
    pub hidden: bool,
}

pub(super) struct Visibility<'a> {
    faces: &'a [Face],
    tree: Tree,
}

impl<'a> Visibility<'a> {
    pub fn new(faces: &'a [Face], budget: &mut Budget, at: SourceId) -> Res<Self> {
        let n = faces.len();
        let bytes = n
            .checked_mul(192)
            .ok_or_else(|| Failure::budget(at, "3D operation counter overflow"))?;
        let width = (usize::BITS - n.leading_zeros()) as usize;
        budget.charge(at, n * width, bytes)?;
        let tree = Tree::from_bounds(faces.iter().map(|f| f.bounds), budget, at)?;
        Ok(Self { faces, tree })
    }

    pub fn candidates(&self, bounds: Bounds, budget: &mut Budget) -> Res<Vec<&'a Face>> {
        let mut result = Vec::new();
        self.tree.visit(bounds, self.tree.at, budget, |i, _| {
            result.push(&self.faces[i]);
            Ok(true)
        })?;
        Ok(result)
    }

    pub fn surface(
        &self,
        face: &Face,
        at: SourceId,
        mut trace: Option<&mut Trace>,
        budget: &mut Budget,
    ) -> Res<Vec<Polygon>> {
        let first = trace.as_deref().map_or(0, Vec::len);
        let mut pieces = vec![face.points.clone()];
        let mut next = Vec::new();
        let mut distances = Vec::new();
        self.tree.visit(face.bounds, at, budget, |i, budget| {
            let other = &self.faces[i];
            if face.index == other.index {
                return Ok(true);
            }
            let mut cut = false;
            for piece in pieces.drain(..) {
                cut |= other.subtract(piece, face.index, &mut next, &mut distances, budget, at)?;
            }
            if cut {
                if let Some(records) = &mut trace {
                    budget.charge(at, 1, 128)?;
                    records.push([face.source, -2, other.source, next.len() as i64]);
                }
            }
            std::mem::swap(&mut pieces, &mut next);
            Ok(!pieces.is_empty())
        })?;
        if let Some(records) = trace {
            let mut visible = 0;
            for piece in &pieces {
                if area(piece, budget, at)? > TRACE_AREA {
                    visible += 1;
                }
            }
            if visible == 0 {
                records.truncate(first);
            } else {
                budget.charge(at, 1, 128)?;
                records.push([
                    face.source,
                    -1,
                    face.points.len() as i64,
                    if records.len() == first { 1 } else { visible },
                ]);
            }
        }
        Ok(pieces)
    }

    pub fn edge(
        &self,
        a: V3,
        b: V3,
        at: SourceId,
        trace: bool,
        include_hidden: bool,
        budget: &mut Budget,
    ) -> Res<Vec<Segment>> {
        let mut owners = HashMap::new();
        let mut hidden = Vec::new();
        let bounds = [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[0].max(b[0]),
            a[1].max(b[1]),
        ];
        let complete = self.tree.visit(bounds, at, budget, |i, budget| {
            let face = &self.faces[i];
            budget.charge(at, face.edges.len() + 1, 64)?;
            if let Some((lo, hi)) = face.covered(a, b, budget, at)? {
                if (lo, hi) == (0.0, 1.0) {
                    return Ok(false);
                }
                if trace {
                    budget.charge(at, 1, 128)?;
                    owners.insert(lo.to_bits(), face.source);
                    owners.insert(hi.to_bits(), face.source);
                }
                hidden.push((lo, hi));
            }
            Ok(true)
        })?;

        // Both channels use the same interval union. Frustum clipping does
        // not create hidden strokes. Only interior endpoints need owners.
        let mut result = Vec::new();
        let mut emit = |lo: f64, hi: f64, concealed: bool, budget: &mut Budget| -> Res<()> {
            if concealed {
                budget.charge(at, 1, 96)?;
            }
            result.push(Segment {
                a: lerp(a, b, lo),
                b: lerp(a, b, hi),
                left: if trace && lo != 0.0 {
                    owners[&lo.to_bits()]
                } else {
                    -2
                },
                right: if trace && hi != 1.0 {
                    owners[&hi.to_bits()]
                } else {
                    -2
                },
                hidden: concealed,
            });
            Ok(())
        };
        let mut cursor = 0.0;
        if complete {
            for (lo, hi) in uncovered(hidden, 1.0, budget, at)? {
                budget.poll(at)?;
                // Sub-pixel gaps from neighboring faces disagreeing by a few
                // ulps must not reset the dash phase of a concealed edge.
                if include_hidden
                    && lo > 0.0
                    && hi < 1.0
                    && (hi - lo) * (a[0] - b[0]).abs().max((a[1] - b[1]).abs()) <= 1e-10
                {
                    continue;
                }
                if include_hidden && cursor < lo {
                    emit(cursor, lo, true, budget)?;
                }
                emit(lo, hi, false, budget)?;
                cursor = hi;
            }
        }
        if include_hidden && cursor < 1.0 {
            emit(cursor, 1.0, true, budget)?;
        }
        Ok(result)
    }

    pub fn visible(&self, p: V3, at: SourceId, budget: &mut Budget) -> Res<bool> {
        self.tree
            .visit([p[0], p[1], p[0], p[1]], at, budget, |i, budget| {
                let face = &self.faces[i];
                budget.charge(at, face.edges.len() + 1, 0)?;
                let tolerance = DEPTH_EPSILON * face.max_depth.max(p[2].abs());
                if face.distance(p, tolerance) <= 0.0 {
                    return Ok(true);
                }
                for &plane in &face.edges {
                    budget.poll(at)?;
                    if plane_value(plane, p) < 0.0 {
                        return Ok(true);
                    }
                }
                Ok(false)
            })
    }
}
