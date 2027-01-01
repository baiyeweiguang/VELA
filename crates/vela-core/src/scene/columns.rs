//! Immutable leaves of the numeric scene. Source positions, material and each
//! coordinate are independent columns. Uniform columns take a single value.
//! A materialized tree is an observation of a snapshot, never its update log.
use super::{Cap, Color, Geometry, Join, Node, NodeKind, Paint, Stroke, Verb, IDENTITY};
use serde::{Serialize, Serializer};
use std::ops::{Deref, DerefMut};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, OnceLock,
};

pub(crate) const ROWS: usize = crate::runtime::BATCH_ROWS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shape {
    Rect,
    Circle,
    Ellipse,
    Line,
}
impl Shape {
    pub(crate) fn geometry(self, [x, y, a, b]: [f64; 4]) -> Geometry {
        match self {
            Self::Rect => Geometry::Rect(x, y, a, b),
            Self::Circle => Geometry::Circle(x, y, a),
            Self::Ellipse => Geometry::Ellipse(x, y, a, b),
            Self::Line => Geometry::Path(Arc::new([Verb::Move(x, y), Verb::Line(a, b)])),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Material {
    pub fill: Color,
    pub stroke: Option<(Color, f64)>,
    pub opacity: f64,
}
impl PartialEq for Material {
    fn eq(&self, other: &Self) -> bool {
        let stroke = |(color, width): (Color, f64)| (color, width.to_bits());
        self.fill == other.fill
            && self.opacity.to_bits() == other.opacity.to_bits()
            && self.stroke.map(stroke) == other.stroke.map(stroke)
    }
}
impl Material {
    fn paint(self) -> (Option<Paint>, Option<Stroke>) {
        let fill = (self.fill[3] != 0).then_some(Paint::Solid(self.fill));
        let stroke = self.stroke.map(|(c, width)| Stroke {
            paint: Paint::Solid(c),
            width,
            cap: Cap::Butt,
            join: Join::Miter,
            miter_limit: 4.,
            dash: Arc::new([]),
            dash_offset: 0.,
        });
        (fill, stroke)
    }
    pub(crate) fn node(self, origin: usize, geometry: Arc<Geometry>) -> Node {
        let (fill, stroke) = self.paint();
        Node {
            origin,
            id: None,
            transform: IDENTITY,
            opacity: self.opacity,
            clip: None,
            kind: NodeKind::Draw {
                geometry,
                fill,
                stroke,
                even_odd: false,
            },
        }
    }
}

#[derive(Clone)]
enum Field<T> {
    Scalar(T),
    Dense(Box<[T; ROWS]>),
}
impl<T: Copy + PartialEq> Field<T> {
    #[inline]
    fn at(&self, i: usize) -> T {
        match self {
            Self::Scalar(x) => *x,
            Self::Dense(xs) => xs[i],
        }
    }
    #[inline]
    fn put(&mut self, i: usize, v: T) {
        match self {
            Self::Scalar(x) if *x == v => (),
            Self::Scalar(x) => {
                let mut all = [*x; ROWS];
                all[i] = v;
                *self = Self::Dense(Box::new(all));
            }
            Self::Dense(xs) => xs[i] = v,
        }
    }
}

// Bit columns retain -0.0 even when the entire page otherwise broadcasts 0.
#[derive(Clone)]
pub(crate) struct Page {
    /// Logical cost of a precomputed static page. Dynamic rows debit execution directly.
    pub(crate) ops: u32,
    shape: Field<Shape>,
    coordinates: [Field<u64>; 4],
    material: Field<Material>,
    origin: Field<usize>,
    // Optional identity for geometries also shared by individual port reads.
    handles: Option<Arc<[Option<Arc<Geometry>>; ROWS]>>,
}
impl Page {
    pub(crate) fn new(shape: Shape, args: [f64; 4], material: Material, origin: usize) -> Self {
        Self {
            ops: 0,
            shape: Field::Scalar(shape),
            coordinates: args.map(|x| Field::Scalar(x.to_bits())),
            material: Field::Scalar(material),
            origin: Field::Scalar(origin),
            handles: None,
        }
    }
    // A conservative subset of Geometry::validate. Bounding magnitudes
    // by MAX/2 also proves all endpoint additions and subtractions finite.
    // A rejected column replays through the ordinary source-ordered checks.
    pub(crate) fn packed(
        shape: Shape,
        args: [Option<&[f64; ROWS]>; 4],
        material: Material,
        origin: usize,
    ) -> Option<Self> {
        if shape == Shape::Line {
            return None;
        }
        for (j, xs) in args.iter().enumerate() {
            if let Some(xs) = xs {
                let min = if j < 2 { -f64::MAX / 2. } else { 0. };
                if !xs
                    .iter()
                    .fold(true, |ok, &x| ok & (x >= min) & (x <= f64::MAX / 2.))
                {
                    return None;
                }
            }
        }
        let mut p = Self::new(shape, [0.; 4], material, origin);
        for (f, xs) in p.coordinates.iter_mut().zip(args) {
            if let Some(xs) = xs {
                let first = xs[0].to_bits();
                *f = if xs
                    .iter()
                    .fold(true, |same, x| same & (first == x.to_bits()))
                {
                    Field::Scalar(first)
                } else {
                    Field::Dense(Box::new(xs.map(f64::to_bits)))
                };
            }
        }
        Some(p)
    }

    pub(crate) fn uniform_material(&self) -> Option<Material> {
        match self.material {
            Field::Scalar(m) => Some(m),
            _ => None,
        }
    }

    pub(crate) fn coordinate_changes(&self, prior: &Self) -> u64 {
        let mut changed = 0;
        for (new, old) in self.coordinates.iter().zip(&prior.coordinates) {
            if let (Field::Scalar(x), Field::Scalar(y)) = (new, old) {
                if x != y {
                    return u64::MAX;
                }
            } else {
                for i in 0..ROWS {
                    changed |= u64::from(new.at(i) != old.at(i)) << i;
                }
            }
        }
        changed
    }

    pub(crate) fn origin(&self, i: usize) -> usize {
        self.origin.at(i)
    }
    pub(crate) fn args(&self, i: usize) -> [f64; 4] {
        std::array::from_fn(|k| f64::from_bits(self.coordinates[k].at(i)))
    }
    pub(crate) fn shape(&self, i: usize) -> Shape {
        self.shape.at(i)
    }
    pub(crate) fn material(&self, i: usize) -> Material {
        self.material.at(i)
    }
    pub(crate) fn put_material(&mut self, i: usize, material: Material, origin: usize) {
        self.material.put(i, material);
        self.origin.put(i, origin);
    }
    pub(crate) fn put_geometry(
        &mut self,
        i: usize,
        shape: Shape,
        args: [f64; 4],
        handle: Option<Arc<Geometry>>,
    ) {
        self.shape.put(i, shape);
        for (field, x) in self.coordinates.iter_mut().zip(args) {
            field.put(i, x.to_bits());
        }
        if handle.is_some() || self.handles.is_some() {
            let slots = self
                .handles
                .get_or_insert_with(|| Arc::new(std::array::from_fn(|_| None)));
            Arc::make_mut(slots)[i] = handle;
        }
    }
    fn geometry(&self, i: usize) -> Geometry {
        self.shape.at(i).geometry(self.args(i))
    }
    fn node(&self, i: usize, shift: isize) -> Node {
        let geometry = self
            .handles
            .as_ref()
            .and_then(|handles| handles[i].clone())
            .unwrap_or_else(|| Arc::new(self.geometry(i)));
        self.material
            .at(i)
            .node(self.origin(i).checked_add_signed(shift).unwrap(), geometry)
    }
}

#[derive(Clone)]
struct Leaf {
    page: Arc<Page>,
    shift: isize,
}
#[derive(Clone, Default)]
struct Branch {
    leaves: Arc<Vec<Leaf>>,
    shift: isize,
}

// Two directory levels cover the entire VM node budget. An edit copies one
// branch and one page. Suffix relocations change directory offsets only.
#[derive(Clone, Default)]
pub(crate) struct Directory(Vec<Branch>);
impl Directory {
    fn leaf(&self, idx: usize) -> (&Leaf, isize) {
        let b = &self.0[idx / ROWS];
        let l = &b.leaves[idx % ROWS];
        (l, l.shift + b.shift)
    }
    pub(crate) fn page(&self, idx: usize) -> &Arc<Page> {
        &self.leaf(idx).0.page
    }
    pub(crate) fn put(&mut self, idx: usize, page: Arc<Page>, shift: isize) {
        let b = idx / ROWS;
        if self.0.len() == b {
            self.0.push(Branch::default());
        }
        let branch = &mut self.0[b];
        let leaf = Leaf {
            page,
            shift: shift - branch.shift,
        };
        let leaves = Arc::make_mut(&mut branch.leaves);
        if idx % ROWS == leaves.len() {
            leaves.push(leaf)
        } else {
            leaves[idx % ROWS] = leaf
        }
    }
    pub(crate) fn truncate(&mut self, pages: usize) {
        self.0.truncate(pages.div_ceil(ROWS));
        if !pages.is_multiple_of(ROWS) {
            let tail = self.0.last_mut().unwrap();
            if tail.leaves.len() > pages % ROWS {
                Arc::make_mut(&mut tail.leaves).truncate(pages % ROWS);
            }
        }
    }
    pub(crate) fn shift(&mut self, start: usize, delta: isize) {
        for (i, b) in self.0.iter_mut().enumerate().skip(start / ROWS) {
            if i * ROWS >= start {
                b.shift += delta;
            } else {
                for leaf in &mut Arc::make_mut(&mut b.leaves)[start % ROWS..] {
                    leaf.shift += delta;
                }
            }
        }
    }
}

pub(crate) struct Columns {
    id: u64,
    parent: Option<u64>,
    changes: Box<[usize]>,
    len: usize,
    pub(crate) pages: Directory,
    flat: OnceLock<Arc<[Node]>>,
}
impl Columns {
    pub(crate) fn seal(
        pages: Directory,
        len: usize,
        parent: Option<u64>,
        changes: Vec<usize>,
    ) -> Arc<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |x| x.checked_add(1))
            .expect("exhausted scene identities");
        Arc::new(Self {
            id,
            parent,
            changes: changes.into_boxed_slice(),
            len,
            pages,
            flat: OnceLock::new(),
        })
    }
    pub(crate) fn len(&self) -> usize {
        self.len
    }
    pub(crate) fn id(&self) -> u64 {
        self.id
    }
    pub(crate) fn parent(&self) -> Option<u64> {
        self.parent
    }
    pub(crate) fn changes(&self) -> &[usize] {
        &self.changes
    }
    pub(crate) fn resident_bytes(&self) -> usize {
        self.len * 176 + self.changes.len() * size_of::<usize>() + 512
    }
    pub(crate) fn cost(&self) -> usize {
        // Reserve possible flat observation too, so dereferencing an exposed
        // snapshot cannot bypass the cache's weight limit.
        self.resident_bytes() + self.len * (size_of::<Node>() + size_of::<Geometry>())
    }
    pub(crate) fn draw(&self, i: usize) -> (usize, Geometry, Option<Paint>, Option<Stroke>, f64) {
        let (leaf, shift) = self.pages.leaf(i / ROWS);
        let page = &leaf.page;
        let j = i % ROWS;
        let mat = page.material.at(j);
        let (fill, stroke) = mat.paint();
        (
            page.origin(j).checked_add_signed(shift).unwrap(),
            page.geometry(j),
            fill,
            stroke,
            mat.opacity,
        )
    }
    pub(crate) fn node(&self, i: usize) -> Node {
        let (leaf, shift) = self.pages.leaf(i / ROWS);
        leaf.page.node(i % ROWS, shift)
    }
    fn flat(&self) -> &Arc<[Node]> {
        self.flat
            .get_or_init(|| (0..self.len).map(|i| self.node(i)).collect())
    }
}

/// A sequence owns its leaves, never a copy of their rows. Retained ranges
/// point into the original template, which may also be held by an older pose.
struct Sequence {
    parts: Vec<Part>,
    len: usize,
    flat: OnceLock<Arc<[Node]>>,
}
#[derive(Clone)]
enum Part {
    Nodes(Arc<[Node]>, std::ops::Range<usize>),
    Columns(Arc<Columns>),
}
#[derive(Clone, Copy)]
pub(crate) enum Fragment<'a> {
    Nodes(&'a [Node]),
    Columns(&'a Columns),
}
impl Part {
    fn view(&self) -> Fragment<'_> {
        match self {
            Self::Nodes(a, r) => Fragment::Nodes(&a[r.clone()]),
            Self::Columns(c) => Fragment::Columns(c),
        }
    }
}
#[derive(Default)]
pub(crate) struct SequenceBuilder(Vec<Part>);
impl SequenceBuilder {
    pub fn retain(&mut self, rows: &Arc<[Node]>, range: std::ops::Range<usize>) {
        if !range.is_empty() {
            self.0.push(Part::Nodes(rows.clone(), range));
        }
    }
    pub fn append(&mut self, nodes: &SceneNodes) {
        match &nodes.0 {
            Storage::Flat(a) => self.retain(a, 0..a.len()),
            Storage::Columns(c) => self.0.push(Part::Columns(c.clone())),
            Storage::Sequence(s) => self.0.extend_from_slice(&s.parts),
        }
    }
    pub fn finish(self) -> SceneNodes {
        let len = self
            .0
            .iter()
            .map(|p| match p {
                Part::Nodes(_, range) => range.len(),
                Part::Columns(c) => c.len(),
            })
            .sum();
        SceneNodes(Storage::Sequence(Arc::new(Sequence {
            parts: self.0,
            len,
            flat: OnceLock::new(),
        })))
    }
}

#[derive(Clone)]
enum Storage {
    Flat(Arc<[Node]>),
    Columns(Arc<Columns>),
    Sequence(Arc<Sequence>),
}
/// An ordered scene sequence. Only explicit slice observations require
/// contiguous materialization. Normal consumers traverse the leaves.
#[derive(Clone)]
pub struct SceneNodes(Storage);
impl SceneNodes {
    pub(crate) fn concat(mut parts: Vec<Self>) -> Self {
        if parts.len() <= 1 {
            return parts.pop().unwrap_or_default();
        }
        let mut builder = SequenceBuilder::default();
        for p in &parts {
            builder.append(p);
        }
        builder.finish()
    }
    pub(crate) fn fragments(&self) -> impl Iterator<Item = Fragment<'_>> {
        let (single, parts): (_, &[Part]) = match &self.0 {
            Storage::Flat(a) => (Some(Fragment::Nodes(a)), &[]),
            Storage::Columns(c) => (Some(Fragment::Columns(c)), &[]),
            Storage::Sequence(s) => (None, &s.parts),
        };
        single.into_iter().chain(parts.iter().map(Part::view))
    }
    /// Only authored nodes can have ids or own vector layers.
    pub(crate) fn authored(&self) -> impl Iterator<Item = &Node> {
        self.fragments().flat_map(|p| match p {
            Fragment::Nodes(a) => a,
            Fragment::Columns(_) => &[],
        })
    }
    pub(crate) fn try_visit<E>(
        &self,
        mut visit: impl FnMut(&Node) -> Result<(), E>,
    ) -> Result<(), E> {
        for part in self.fragments() {
            match part {
                Fragment::Nodes(nodes) => nodes.iter().try_for_each(&mut visit)?,
                Fragment::Columns(c) => (0..c.len()).try_for_each(|i| visit(&c.node(i)))?,
            }
        }
        Ok(())
    }
    pub(crate) fn overhead(&self) -> usize {
        match &self.0 {
            // A flat observation of mixed output owns an additional copy
            // of the authored rows in addition to the numeric projection.
            Storage::Sequence(s) => {
                size_of::<Sequence>()
                    + s.parts.capacity() * size_of::<Part>()
                    + s.parts
                        .iter()
                        .map(|p| match p {
                            Part::Nodes(_, range) => range.len() * size_of::<Node>(),
                            Part::Columns(_) => 0,
                        })
                        .sum::<usize>()
            }
            _ => 0,
        }
    }
    pub(crate) fn has_columns(&self) -> bool {
        self.fragments().any(|part| match part {
            Fragment::Columns(_) => true,
            Fragment::Nodes(a) => a
                .iter()
                .any(|node| matches!(&node.kind, NodeKind::Group(g) if g.has_columns())),
        })
    }
    pub(crate) fn columns(&self) -> Option<&Columns> {
        match &self.0 {
            Storage::Columns(c) => Some(c),
            _ => None,
        }
    }
    pub fn len(&self) -> usize {
        match &self.0 {
            Storage::Flat(n) => n.len(),
            Storage::Columns(c) => c.len(),
            Storage::Sequence(s) => s.len,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Visit the local geometry of every draw in source order, descending
    /// through groups. Vector layers have no exposed primitive geometry.
    pub fn visit_geometry(&self, mut visit: impl FnMut(&Geometry)) {
        fn walk(nodes: &SceneNodes, visit: &mut impl FnMut(&Geometry)) {
            for part in nodes.fragments() {
                match part {
                    Fragment::Nodes(nodes) => {
                        for node in nodes {
                            match &node.kind {
                                NodeKind::Group(children) => walk(children, visit),
                                NodeKind::Draw { geometry, .. } => visit(geometry),
                                NodeKind::Vector(_) => {}
                            }
                        }
                    }
                    Fragment::Columns(data) => {
                        for page in 0..data.len.div_ceil(ROWS) {
                            let leaf = data.pages.page(page);
                            for i in 0..(data.len - page * ROWS).min(ROWS) {
                                visit(&leaf.geometry(i));
                            }
                        }
                    }
                }
            }
        }
        walk(self, &mut visit)
    }
    #[cfg(test)]
    pub(crate) fn materialized(&self) -> bool {
        match &self.0 {
            Storage::Flat(_) => true,
            Storage::Columns(c) => c.flat.get().is_some(),
            Storage::Sequence(s) => s.flat.get().is_some(),
        }
    }
}
impl Deref for SceneNodes {
    type Target = Arc<[Node]>;
    fn deref(&self) -> &Self::Target {
        match &self.0 {
            Storage::Flat(nodes) => nodes,
            Storage::Columns(c) => c.flat(),
            Storage::Sequence(s) => s.flat.get_or_init(|| {
                let mut nodes = Vec::with_capacity(s.len);
                for part in self.fragments() {
                    match part {
                        Fragment::Nodes(a) => nodes.extend_from_slice(a),
                        Fragment::Columns(c) => nodes.extend((0..c.len()).map(|i| c.node(i))),
                    }
                }
                nodes.into()
            }),
        }
    }
}
impl DerefMut for SceneNodes {
    fn deref_mut(&mut self) -> &mut Self::Target {
        if !matches!(self.0, Storage::Flat(_)) {
            self.0 = Storage::Flat(Arc::clone(self));
        }
        let Storage::Flat(n) = &mut self.0 else {
            unreachable!()
        };
        n
    }
}
impl From<Arc<Columns>> for SceneNodes {
    fn from(c: Arc<Columns>) -> Self {
        Self(Storage::Columns(c))
    }
}
impl From<Arc<[Node]>> for SceneNodes {
    fn from(v: Arc<[Node]>) -> Self {
        Self(Storage::Flat(v))
    }
}
impl<const N: usize> From<Arc<[Node; N]>> for SceneNodes {
    fn from(v: Arc<[Node; N]>) -> Self {
        Self(Storage::Flat(v))
    }
}
impl From<Vec<Node>> for SceneNodes {
    fn from(v: Vec<Node>) -> Self {
        Self(Storage::Flat(v.into()))
    }
}
impl Default for SceneNodes {
    fn default() -> Self {
        Self(Storage::Flat(Arc::default()))
    }
}
impl PartialEq for SceneNodes {
    fn eq(&self, rhs: &Self) -> bool {
        **self == **rhs
    }
}
impl std::fmt::Debug for SceneNodes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.deref().fmt(f)
    }
}
impl Serialize for SceneNodes {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut seq = s.serialize_seq(Some(self.len()))?;
        self.try_visit(|node| seq.serialize_element(node))?;
        seq.end()
    }
}

#[test]
fn suffix_relocation_shares_complete_branches_and_preserves_old_origins() {
    let mut base = Directory::default();
    let page = Arc::new(Page::new(
        Shape::Rect,
        [0.; 4],
        Material {
            fill: [0; 4],
            stroke: None,
            opacity: 1.,
        },
        0,
    ));
    for i in 0..ROWS * 3 {
        base.put(i, page.clone(), i as isize);
    }
    let mut next = base.clone();
    next.shift(1, 9);
    next.shift(ROWS * 2, -4);
    assert!(!Arc::ptr_eq(&base.0[0].leaves, &next.0[0].leaves));
    for i in 1..3 {
        assert!(Arc::ptr_eq(&base.0[i].leaves, &next.0[i].leaves));
    }
    next.put(ROWS + 1, page, 42);
    next.truncate(ROWS * 2 + 1);
    assert_eq!(next.leaf(0).1, 0);
    assert_eq!(next.leaf(1).1, 10);
    assert_eq!(next.leaf(ROWS + 1).1, 42);
    assert_eq!(next.leaf(ROWS * 2).1, (ROWS * 2 + 5) as isize);
    assert_eq!(base.leaf(ROWS * 2 + 1).1, (ROWS * 2 + 1) as isize);
}
