//! Deterministic decimal serialization, union boundaries and projected strokes.
use super::visibility::Visibility;
use super::*;
use crate::path::Verb;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::{cmp::Ordering, sync::Arc};

/// Core coordinates and precisions are validated on entry to the scene binding.
/// The extra precision beyond the SVG grid is used for support-line matching.
pub fn round_decimal(value: f64, digits: i32) -> f64 {
    const SCALE: [f64; 11] = [1., 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10];
    const LIMIT: f64 = (1_u64 << 53) as f64;
    let magnitude = value.abs();
    if magnitude >= LIMIT {
        return value;
    }
    let scale = SCALE[digits as usize];
    let product = magnitude * scale;
    if product > LIMIT {
        return value;
    }

    // A binary product can land exactly on a decimal halfway point despite
    // the input being just to one side (2.675 * 100). Recover the residual
    // before breaking exact ties toward the even integer.
    let mut integer = product.floor();
    let fraction = product - integer;
    if fraction == 0.5 {
        let error = magnitude.mul_add(scale, -product);
        if error > 0.0 || (error == 0.0 && (integer as u64 & 1) != 0) {
            integer += 1.0;
        }
    } else if fraction > 0.5 {
        integer += 1.0;
    }
    (integer / scale).copysign(value)
}

fn write_decimal(result: &mut String, value: f64, digits: i32) {
    let start = result.len();
    write!(result, "{:.*}", digits as usize, value).expect("writing to String");
    if digits != 0 {
        let trimmed = result.trim_end_matches('0').trim_end_matches('.').len();
        result.truncate(trimmed);
    }
    if &result[start..] == "-0" {
        result.truncate(start);
        result.push('0');
    }
}

pub fn fmt(value: f64, digits: i32) -> String {
    let mut result = String::with_capacity(16);
    write_decimal(&mut result, value, digits);
    result
}

pub fn xy(point: V3, digits: i32) -> String {
    let mut result = String::with_capacity(32);
    write_decimal(&mut result, point[0], digits);
    result.push(' ');
    write_decimal(&mut result, point[1], digits);
    result
}

fn between(a: V3, b: V3, c: V3) -> bool {
    let (x, y) = (b[0] - a[0], b[1] - a[1]);
    let (u, v) = (c[0] - b[0], c[1] - b[1]);
    x * u + y * v >= 0.0
        && (x * v - y * u).abs() <= 1e-10 * x.abs().max(y.abs()).max(u.abs()).max(v.abs())
}

// Depth was discarded after visibility, so point equality is now 2D.
fn simplify(points: &mut Polygon, closed: bool, budget: &mut Budget, at: SourceId) -> Res<()> {
    let mut size = 0;
    for i in 0..points.len() {
        budget.poll(at)?;
        let p = points[i];
        if size != 0 && points[size - 1] == p {
            continue;
        }
        while size >= 2 && between(points[size - 2], points[size - 1], p) {
            budget.poll(at)?;
            size -= 1;
        }
        points[size] = p;
        size += 1;
    }
    let mut first = 0;
    while closed && size - first >= 3 {
        budget.poll(at)?;
        if points[size - 1] == points[first]
            || between(points[size - 2], points[size - 1], points[first])
        {
            size -= 1;
        } else if between(points[size - 1], points[first], points[first + 1]) {
            first += 1;
        } else {
            break;
        }
    }
    points.truncate(size);
    points.drain(..first);
    Ok(())
}

fn rounded(p: V3, digits: i32) -> V3 {
    [
        round_decimal(p[0], digits),
        round_decimal(p[1], digits),
        0.0,
    ]
}

fn compact(
    points: &mut Polygon,
    closed: bool,
    digits: i32,
    budget: &mut Budget,
    at: SourceId,
) -> Res<()> {
    simplify(points, closed, budget, at)?;
    for p in points.iter_mut() {
        budget.poll(at)?;
        *p = rounded(*p, digits);
    }
    simplify(points, closed, budget, at)
}

pub(super) fn point(p: V3, digits: i32) -> [f64; 2] {
    [
        round_decimal(p[0], digits) + 0.,
        round_decimal(p[1], digits) + 0.,
    ]
}

// Input coordinates are already quantized by compact(). The product is
// rounded only to recover the integral grid index, never to change a point.
pub(super) fn grid(value: f64, digits: i32) -> Option<i128> {
    let scaled = value * 10f64.powi(digits);
    (scaled.abs() < (1u64 << 51) as f64).then(|| scaled.round_ties_even() as i128)
}

// Charge the exact unoptimized SVG length without allocating coordinates.
fn width(value: f64, digits: i32) -> usize {
    let Some(grid) = grid(value, digits) else {
        return fmt(value, digits).len();
    };
    let mut n = grid.unsigned_abs();
    if n == 0 {
        return 1;
    }
    let mut decimals = digits as usize;
    while decimals > 0 && n % 10 == 0 {
        decimals -= 1;
        n /= 10;
    }
    (n.ilog10() as usize + 1).max(decimals + 1) + usize::from(decimals > 0) + usize::from(grid < 0)
}

#[derive(Default, Debug, Clone, PartialEq)]
pub struct Polyline {
    pub verbs: Arc<[Verb]>,
    bytes: usize,
}
impl Polyline {
    pub fn len(&self) -> usize {
        self.bytes
    }
    pub fn is_empty(&self) -> bool {
        self.verbs.is_empty()
    }
    pub fn svg(&self, digits: i32) -> String {
        let mut out = String::with_capacity(self.bytes);
        for v in self.verbs.iter() {
            match *v {
                Verb::Move(x, y) | Verb::Line(x, y) => {
                    out.push(if matches!(v, Verb::Move(..)) {
                        'M'
                    } else {
                        'L'
                    });
                    write_decimal(&mut out, x, digits);
                    out.push(' ');
                    write_decimal(&mut out, y, digits);
                }
                Verb::Close => out.push('Z'),
                _ => unreachable!("projected polyline"),
            }
        }
        debug_assert_eq!(out.len(), self.bytes);
        out
    }
}

#[derive(Default)]
struct PathBuffer {
    verbs: Vec<Verb>,
    length: usize,
}
impl PathBuffer {
    fn extend(
        &mut self,
        points: &[V3],
        closed: bool,
        digits: i32,
        budget: &mut Budget,
        at: SourceId,
    ) -> Res<()> {
        for (i, &[x, y, _]) in points.iter().enumerate() {
            budget.poll(at)?;
            self.length += 2 + width(x, digits) + width(y, digits);
            if closed {
                budget.check_length(at, self.length)?;
            }
            // Open strokes are billed once, with the completed length.
            if self.length <= budget.limits.string {
                self.verbs.push(if i == 0 {
                    Verb::Move(x + 0., y + 0.)
                } else {
                    Verb::Line(x + 0., y + 0.)
                });
            }
        }
        if closed {
            self.length += 1;
            budget.check_length(at, self.length)?;
            self.verbs.push(Verb::Close);
        }
        Ok(())
    }
    fn finish(self, budget: &mut Budget, at: SourceId) -> Res<Polyline> {
        if self.length > budget.limits.string {
            budget.string(at, self.length)?;
        }
        Ok(Polyline {
            verbs: self.verbs.into(),
            bytes: self.length,
        })
    }
}

// Finite coordinates used in ordered maps. Signed zeros name the same vertex.
#[derive(Clone, Copy, PartialEq)]
struct Coord(f64);

impl Eq for Coord {}
impl PartialOrd for Coord {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Coord {
    fn cmp(&self, other: &Self) -> Ordering {
        if self == other {
            Ordering::Equal
        } else {
            self.0.total_cmp(&other.0)
        }
    }
}

type Key = (Coord, Coord);

fn key(v: V3, axis: usize) -> Key {
    (Coord(v[axis]), Coord(v[1 - axis]))
}

struct Run {
    end: Key,
    count: usize,
}

struct Vertex {
    point: V3,
    outgoing: Vec<Run>,
}

struct Support {
    axis: usize,
    events: BTreeMap<Key, i64>,
}

/// Sweep directed edges along their support lines. Equal and opposite runs
/// cancel, including a long shared edge split into several shorter ones.
/// Support lines and vertices retain insertion order, outgoing runs are LIFO.
pub(super) fn boundary(
    pieces: &[Polygon],
    digits: i32,
    budget: &mut Budget,
    at: SourceId,
) -> Res<Polyline> {
    let mut lines = BTreeMap::new();
    let mut supports = Vec::new();
    for piece in pieces {
        let bytes = piece
            .len()
            .checked_mul(256)
            .ok_or_else(|| Failure::budget(at, "3D operation counter overflow"))?;
        budget.charge(at, piece.len(), bytes)?;
        for (k, &a) in piece.iter().enumerate() {
            budget.poll(at)?;
            let b = piece[(k + 1) % piece.len()];
            let (p, q) = (rounded(a, 6), rounded(b, 6));
            if p == q {
                continue;
            }
            let axis = usize::from((a[0] - b[0]).abs() < (a[1] - b[1]).abs());
            let j = 1 - axis;
            let slope = (b[j] - a[j]) / (b[axis] - a[axis]);
            let line = (
                axis,
                Coord(round_decimal(slope, 9)),
                Coord(round_decimal(a[j] - slope * a[axis], 7)),
            );
            let index = *lines.entry(line).or_insert_with(|| {
                supports.push(Support {
                    axis,
                    events: BTreeMap::new(),
                });
                supports.len() - 1
            });
            let events = &mut supports[index].events;
            *events.entry(key(p, axis)).or_default() += 1;
            *events.entry(key(q, axis)).or_default() -= 1;
        }
    }

    let mut lookup = BTreeMap::new();
    let mut vertices = Vec::new();
    for Support { axis, events } in supports {
        let mut winding = 0_i64;
        let mut previous = [0.0; 3];
        for ((Coord(x), Coord(y)), delta) in events {
            budget.poll(at)?;
            if delta == 0 {
                continue;
            }
            let point = if axis == 0 { [x, y, 0.0] } else { [y, x, 0.0] };
            if winding != 0 {
                let (from, to) = if winding > 0 {
                    (previous, point)
                } else {
                    (point, previous)
                };
                let count = winding.unsigned_abs() as usize;
                budget.charge(at, count, 0)?;
                let index = *lookup.entry(key(from, 0)).or_insert_with(|| {
                    vertices.push(Vertex {
                        point: from,
                        outgoing: Vec::new(),
                    });
                    vertices.len() - 1
                });
                vertices[index].outgoing.push(Run {
                    end: key(to, 0),
                    count,
                });
            }
            winding += delta;
            previous = point;
        }
    }

    let mut result = PathBuffer::default();
    let mut ring = Polygon::new();
    let unclosed = || Failure::geometry(at, "Face boundary is not closed");
    for start in 0..vertices.len() {
        budget.poll(at)?;
        if vertices[start].outgoing.is_empty() {
            continue;
        }
        ring.clear();
        let mut current = start;
        loop {
            budget.poll(at)?;
            let vertex = &mut vertices[current];
            ring.push(vertex.point);
            let run = vertex.outgoing.last_mut().ok_or_else(unclosed)?;
            current = *lookup.get(&run.end).ok_or_else(unclosed)?;
            run.count -= 1;
            if run.count == 0 {
                vertex.outgoing.pop();
            }
            if current == start && vertices[start].outgoing.is_empty() {
                break;
            }
        }

        compact(&mut ring, true, digits, budget, at)?;
        if ring.len() < 3 {
            continue;
        }
        let begin = result.length;
        result.extend(&ring, true, digits, budget, at)?;
        budget.string(at, result.length - begin)?;
    }
    budget.string(at, result.length)?;
    result.finish(budget, at)
}

struct StrokeWriter<'a> {
    shape: &'a Shape,
    digits: i32,
    output: PathBuffer,
    line: Option<[f64; 4]>,
}

impl<'a> StrokeWriter<'a> {
    fn new(shape: &'a Shape, digits: i32) -> Self {
        Self {
            shape,
            digits,
            output: PathBuffer::default(),
            line: None,
        }
    }

    fn emit(&mut self, points: &mut Polygon, budget: &mut Budget) -> Res<()> {
        let at = self.shape.at;
        compact(points, false, self.digits, budget, at)?;
        if points.len() < 2 {
            return Ok(());
        }
        self.line = (self.output.length == 0 && self.shape.kind == Kind::Line && points.len() == 2)
            .then(|| [points[0][0], points[0][1], points[1][0], points[1][1]].map(|x| x + 0.));
        self.output.extend(points, false, self.digits, budget, at)
    }

    fn finish(self, budget: &mut Budget) -> Res<Payload> {
        match self.line {
            Some(points) => Ok(Payload::Line(points)),
            None => Ok(Payload::Path(self.output.finish(budget, self.shape.at)?)),
        }
    }
}

struct Node {
    point: V3,
    neighbors: Vec<(usize, usize)>,
}

// Cuts are always terminals. Original vertex indices can join visible edges.
// With non-round caps only forward, collinear runs may share a subpath.
#[derive(Default)]
struct MeshGraph {
    indices: BTreeMap<(usize, bool, Coord), usize>,
    nodes: Vec<Node>,
    used: Vec<bool>,
    bends: bool,
}

impl MeshGraph {
    fn node(&mut self, id: Option<usize>, point: V3, axis: bool, slope: Coord) -> usize {
        let index = self.nodes.len();
        if let Some(id) = id {
            let i = *self.indices.entry((id, axis, slope)).or_insert(index);
            if i < index {
                self.nodes[i].point = point;
                return i;
            }
        }
        self.nodes.push(Node {
            point,
            neighbors: Vec::new(),
        });
        index
    }

    fn add(&mut self, start: Option<usize>, a: V3, end: Option<usize>, b: V3) {
        let (axis, slope) = if self.bends {
            (false, Coord(0.0))
        } else {
            let (x, y) = (b[0] - a[0], b[1] - a[1]);
            let axis = x.abs() < y.abs();
            (
                axis,
                Coord(round_decimal(if axis { x / y } else { y / x }, 10)),
            )
        };
        let i = self.node(start, a, axis, slope);
        let j = self.node(end, b, axis, slope);
        self.nodes[i].neighbors.push((self.used.len(), j));
        self.nodes[j].neighbors.push((self.used.len(), i));
        self.used.push(false);
    }

    fn walk(&mut self, writer: &mut StrokeWriter<'_>, budget: &mut Budget) -> Res<()> {
        let at = writer.shape.at;
        let mut path = Polygon::new();
        // Freeze the odd degrees before consuming any incident edge.
        let mut odd = Vec::new();
        for (i, node) in self.nodes.iter().enumerate() {
            budget.poll(at)?;
            if node.neighbors.len() % 2 != 0 {
                odd.push(i);
            }
        }
        for start in odd.into_iter().chain(0..self.nodes.len()) {
            budget.poll(at)?;
            while !self.nodes[start].neighbors.is_empty() {
                let mut p = start;
                path.clear();
                path.push(self.nodes[p].point);
                while let Some(&(edge, q)) = self.nodes[p].neighbors.last() {
                    budget.poll(at)?;
                    if self.used[edge] {
                        self.nodes[p].neighbors.pop();
                        continue;
                    }
                    if !self.bends
                        && path.len() > 1
                        && !between(
                            path[path.len() - 2],
                            self.nodes[p].point,
                            self.nodes[q].point,
                        )
                    {
                        break;
                    }
                    self.nodes[p].neighbors.pop();
                    self.used[edge] = true;
                    path.push(self.nodes[q].point);
                    p = q;
                }
                if path.len() > 1 {
                    writer.emit(&mut path, budget)?;
                }
            }
        }
        Ok(())
    }
}

fn coincident(a: V3, b: V3) -> bool {
    (a[0] - b[0]).abs() <= 1e-10 && (a[1] - b[1]).abs() <= 1e-10
}

#[allow(clippy::too_many_arguments)]
pub(super) fn outlines(
    shape: &Shape,
    vertices: &[V3],
    view: &View,
    vis: &Visibility<'_>,
    digits: i32,
    budget: &mut Budget,
    selected: &[u8],
    hidden: &mut Polyline,
) -> Res<Payload> {
    let join = shape.kind == Kind::Mesh && shape.simple_stroke;
    let mut writer = StrokeWriter::new(shape, digits);
    let mut concealed = StrokeWriter::new(shape, digits);
    let mut graph = MeshGraph {
        bends: shape.round_cap,
        ..MeshGraph::default()
    };
    let mut path = Polygon::new();
    let mut fragment = Polygon::new();
    let at = shape.at;
    for (k, strip) in shape.paths.iter().enumerate() {
        if !selected.is_empty() && selected[k] == 0 {
            continue;
        }
        path.clear();
        let mut last = None;
        for pair in strip.windows(2) {
            budget.charge(at, 1, 96)?;
            let (i, j) = (pair[0], pair[1]);
            let Some((first, second)) = view.segment(vertices[i], vertices[j])? else {
                continue;
            };
            for segment in vis.edge(first, second, at, shape.contours.hidden, budget)? {
                budget.poll(at)?;
                let (mut a, mut b) = (segment.a, segment.b);
                let mut start = None;
                let mut end = None;
                if coincident(a, first) && view.contains(vertices[i]) {
                    start = Some(i);
                    a = first;
                }
                if coincident(b, second) && view.contains(vertices[j]) {
                    end = Some(j);
                    b = second;
                }
                a[2] = 0.0;
                b[2] = 0.0;
                if segment.hidden {
                    // Each concealed subpath starts a fresh dash phase.
                    fragment.clear();
                    fragment.extend([a, b]);
                    concealed.emit(&mut fragment, budget)?;
                } else if join {
                    if coincident(a, b) {
                        continue;
                    }
                    budget.charge(at, 2, 640)?;
                    graph.add(start, a, end, b);
                } else {
                    if path.is_empty() || start.is_none() || start != last {
                        if !path.is_empty() {
                            writer.emit(&mut path, budget)?;
                        }
                        path.clear();
                        path.push(a);
                    }
                    path.push(b);
                    last = end;
                }
            }
        }
        if !path.is_empty() {
            writer.emit(&mut path, budget)?;
        }
    }
    if join {
        graph.walk(&mut writer, budget)?;
    }
    if shape.contours.hidden {
        *hidden = concealed.output.finish(budget, at)?;
    }
    writer.finish(budget)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budget() -> Budget<'static> {
        let limits = Limits {
            steps: 1000,
            allocation: 100_000,
            string: 1000,
        };
        Budget::new(limits, 0, 0, || false)
    }

    fn point(x: f64, y: f64) -> V3 {
        [x, y, 1.0]
    }

    #[test]
    fn coplanar_triangles_output_only_the_perimeter() {
        let pieces = [
            vec![point(0., 0.), point(2., 0.), point(2., 1.)],
            vec![point(-0., 0.), point(2., 1.), point(0., 1.)],
        ];
        let mut budget = budget();
        let path = boundary(&pieces, 6, &mut budget, 0).unwrap();
        assert_eq!(path.svg(6), "M0 0L2 0L2 1L0 1Z");
        // Six input edges, four surviving runs, one loop and one final string.
        assert_eq!(budget.steps, 6 + 4 + 2);
        assert_eq!(budget.allocated, 6 * 256 + 2 * 4 * path.len());
    }

    #[test]
    fn a_long_shared_edge_cancels_two_short_edges_at_a_t_junction() {
        let pieces = [
            vec![point(0., 0.), point(2., 0.), point(2., 2.), point(0., 2.)],
            vec![point(2., 0.), point(4., 0.), point(4., 1.), point(2., 1.)],
            vec![point(2., 1.), point(4., 1.), point(4., 2.), point(2., 2.)],
        ];
        assert_eq!(
            boundary(&pieces, 6, &mut budget(), 0).unwrap().svg(6),
            "M0 0L4 0L4 2L0 2Z"
        );
    }

    #[test]
    fn matching_edge_directions_preserve_winding_multiplicity() {
        let triangle = vec![point(0., 0.), point(2., 0.), point(2., 1.)];
        let pieces = [triangle.clone(), triangle];
        assert_eq!(
            boundary(&pieces, 2, &mut budget(), 0).unwrap().svg(2),
            "M0 0L2 0L2 1L0 0L2 0L2 1Z"
        );
    }

    #[test]
    fn fill_limit_checks_each_command_before_billing_a_loop() {
        let pieces = [vec![point(0., 0.), point(2., 0.), point(2., 1.)]];
        let mut budget = budget();
        budget.limits.string = 9;
        let failure = boundary(&pieces, 6, &mut budget, 11).unwrap_err();
        assert_eq!(failure.at, 11);
        assert_eq!(failure.metric, Some(("string", 12)));
        assert_eq!((budget.steps, budget.allocated), (6, 3 * 256));
    }
}
