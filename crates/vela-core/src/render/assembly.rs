//! Assemble linked strokes and faces in model space before projecting them.
use super::{paths::round_decimal, *};
use crate::{Error, Result, Vm};
use num_rational::BigRational;
use num_traits::{ToPrimitive, Zero};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;

fn key(x: f64) -> u64 {
    if x == 0. {
        0
    } else {
        x.to_bits()
    }
}

struct Components {
    parents: Strip,
}

impl Components {
    fn new(size: usize) -> Self {
        Self {
            parents: (0..size).collect(),
        }
    }

    fn find(&mut self, mut i: usize) -> usize {
        while self.parents[i] != i {
            self.parents[i] = self.parents[self.parents[i]];
            i = self.parents[i];
        }
        i
    }

    fn link(&mut self, i: usize, j: usize) {
        let a = self.find(i);
        let b = self.find(j);
        self.parents[a.max(b)] = a.min(b);
    }
}

// Visit groups in first-occurrence order so budget checks and cancellation
// are independent of the hash table's traversal order.
struct Buckets<K, V> {
    index: HashMap<K, usize>,
    groups: Vec<Vec<V>>,
}

impl<K: Eq + Hash, V> Buckets<K, V> {
    fn new() -> Self {
        Self {
            index: HashMap::new(),
            groups: Vec::new(),
        }
    }

    fn push(&mut self, key: K, value: V) {
        let index = self.index.entry(key).or_insert_with(|| {
            self.groups.push(Vec::new());
            self.groups.len() - 1
        });
        self.groups[*index].push(value);
    }
}

#[derive(Clone, Copy)]
struct Bounds {
    lo: V3,
    hi: V3,
}

impl Default for Bounds {
    fn default() -> Self {
        Self {
            lo: [f64::INFINITY; 3],
            hi: [f64::NEG_INFINITY; 3],
        }
    }
}

impl Bounds {
    fn include(&mut self, p: V3) {
        for (j, x) in p.into_iter().enumerate() {
            self.lo[j] = self.lo[j].min(x);
            self.hi[j] = self.hi[j].max(x);
        }
    }
    fn pad(&mut self, delta: f64) {
        for j in 0..3 {
            self.lo[j] -= delta;
            self.hi[j] += delta;
        }
    }
    fn overlaps(&self, rhs: &Self) -> bool {
        (0..3).all(|j| self.lo[j] <= rhs.hi[j] && rhs.lo[j] <= self.hi[j])
    }
}

fn compare(a: f64, b: f64) -> Ordering {
    a.partial_cmp(&b).unwrap_or(Ordering::Equal)
}

fn face_islands(vm: &mut Vm, shape: &Shape) -> Result<Option<Strip>> {
    let vertices = &shape.vertices;
    let faces = &shape.faces;
    let n = faces.len();
    let mut parts = Components::new(n);
    let mut seen = HashMap::new();
    let mut boxes = vec![Bounds::default(); n];
    for (j, (strip, _)) in faces.iter().enumerate() {
        for &index in strip {
            let p = vertices[index];
            parts.link(j, *seen.entry(p.map(key)).or_insert(j));
            boxes[j].include(p);
        }
    }

    // A late bridge may have joined two groups. Only now can we merge bounds.
    let mut roots = Vec::new();
    for j in 0..n {
        let root = parts.find(j);
        if root == j {
            roots.push(j);
        } else {
            let bounds = boxes[j];
            boxes[root].include(bounds.lo);
            boxes[root].include(bounds.hi);
        }
    }
    if roots.len() < 2 {
        return Ok(None);
    }
    for &j in &roots {
        boxes[j].pad(1e-9);
    }
    roots.sort_by(|&i, &j| compare(boxes[i].lo[0], boxes[j].lo[0]));
    let mut active = Strip::new();
    for j in roots {
        vm.charge(shape.at, 1 + active.len(), 0)?;
        active.retain(|&k| boxes[k].hi[0] >= boxes[j].lo[0]);
        for &k in &active {
            if boxes[k].overlaps(&boxes[j]) {
                parts.link(k, j);
            }
        }
        active.push(j);
    }
    for j in 0..n {
        parts.parents[j] = parts.find(j);
    }
    Ok(parts
        .parents
        .iter()
        .any(|&root| root != 0)
        .then_some(parts.parents))
}

type Rounded = [u64; 3];
type Lines = Buckets<(usize, usize, Rounded, Rounded), (f64, f64, usize)>;

fn rounded(p: V3) -> Rounded {
    p.map(|x| key(round_decimal(x, 9)))
}

fn longest(v: V3) -> usize {
    let mut axis = 0;
    for i in 1..3 {
        if v[i].abs() > v[axis].abs() {
            axis = i;
        }
    }
    axis
}

fn distance(a: V3, b: V3) -> f64 {
    let [x, y, z] = sub(a, b);
    norm(x, y, z)
}

// Canonical infinite support lines let a single edge match a subdivided seam.
fn support(lines: &mut Lines, motion: usize, owner: usize, a: V3, b: V3) {
    let d = sub(b, a);
    let axis = longest(d);
    if d[axis].abs() <= 1e-10 {
        return;
    }
    let direction = d.map(|x| x / d[axis]);
    let origin = sub(a, mul(direction, a[axis]));
    lines.push(
        (motion, axis, rounded(direction), rounded(origin)),
        (a[axis].min(b[axis]), a[axis].max(b[axis]), owner),
    );
}

#[derive(Clone, Copy)]
struct Contact {
    p: V3,
    radius: f64,
    owner: usize,
}

#[derive(Default)]
struct Item {
    at: usize,
    painted: bool,
    stroked_face: bool,
    bounds: Bounds,
    ends: Option<[Contact; 2]>,
}

fn sort_cost(vm: &mut Vm, at: usize, n: usize) -> Result<()> {
    vm.charge(at, n * (usize::BITS - n.leading_zeros()) as usize, 0)
}

fn nearby(
    vm: &mut Vm,
    at: usize,
    parts: &mut Components,
    items: &[Item],
    points: &mut [Contact],
) -> Result<()> {
    if points.len() < 2 {
        return Ok(());
    }
    sort_cost(vm, at, points.len())?;
    let mut bounds = Bounds::default();
    let mut reach = 0.0_f64;
    for contact in points.iter() {
        bounds.include(contact.p);
        reach = reach.max(contact.radius);
    }
    let axis = longest(sub(bounds.hi, bounds.lo));
    points.sort_by(|a, b| compare(a.p[axis], b.p[axis]));
    for (k, a) in points.iter().enumerate() {
        for b in &points[k + 1..] {
            if b.p[axis] - a.p[axis] > a.radius + reach {
                break;
            }
            vm.charge(items[a.owner].at, 1, 0)?;
            if distance(a.p, b.p) <= a.radius + b.radius {
                parts.link(a.owner, b.owner);
            }
        }
    }
    Ok(())
}

fn attach(
    vm: &mut Vm,
    at: usize,
    parts: &mut Components,
    items: &[Item],
    ids: &mut [usize],
) -> Result<()> {
    let mut points = Vec::new();
    let mut solids = Vec::new();
    for &i in ids.iter() {
        if let Some(ends) = items[i].ends {
            points.extend(ends);
        }
        if items[i].painted {
            solids.push(i);
        }
    }
    nearby(vm, at, parts, items, &mut points)?;
    if solids.is_empty() {
        return Ok(());
    }
    sort_cost(vm, at, ids.len())?;
    let by_x = |&i: &usize, &j: &usize| compare(items[i].bounds.lo[0], items[j].bounds.lo[0]);
    solids.sort_by(by_x);
    ids.sort_by(by_x);
    let mut active = Strip::new();
    let mut next = 0;
    for &i in ids.iter() {
        let bounds = items[i].bounds;
        while next < solids.len() && items[solids[next]].bounds.lo[0] <= bounds.hi[0] {
            active.push(solids[next]);
            next += 1;
        }
        vm.charge(items[i].at, 1 + active.len(), 0)?;
        active.retain(|&j| items[j].bounds.hi[0] >= bounds.lo[0]);
        for &j in &active {
            if i != j && bounds.overlaps(&items[j].bounds) {
                parts.link(i, j);
            }
        }
    }
    Ok(())
}

fn width(style: &ShapeStyle) -> f64 {
    style
        .style
        .get("stroke-width")
        .and_then(|x| x.strip_suffix("px").unwrap_or(x).trim().parse::<f64>().ok())
        .filter(|x| x.is_finite() && *x >= 0.)
        .unwrap_or(1.)
}

struct Contacts {
    lines: Lines,
    offsets: Buckets<(usize, Vec<Rounded>), Contact>,
    scopes: Buckets<(usize, usize), usize>,
    unit: f64,
}

impl Contacts {
    fn collect(
        &mut self,
        vm: &mut Vm,
        shape: &Shape,
        style: &ShapeStyle,
        owner: usize,
        motion: usize,
        track: Option<&[Matrix]>,
    ) -> Result<Item> {
        let faces = &shape.faces;
        let paths = &shape.paths;
        let mut item = Item {
            at: shape.at,
            ..Item::default()
        };
        if shape.oval.is_some() || (faces.is_empty() && paths.is_empty()) {
            return Ok(item);
        }
        let mut vertices = shape.vertices.clone();
        if let Some(track) = track {
            for p in &mut vertices {
                *p = transformed_point(&track[0], *p).ok_or_else(|| {
                    Error::new(
                        shape.at,
                        "E_3D",
                        "Transformed coordinates exceed the 3D coordinate range",
                    )
                })?;
            }
        }
        let count = vertices.len()
            + faces.iter().map(|f| f.0.len()).sum::<usize>()
            + paths.iter().map(Vec::len).sum::<usize>();
        vm.charge(shape.at, 3 * count, 640 * count)?;
        item.painted = !faces.is_empty();
        item.stroked_face = item.painted && !paths.is_empty();
        let w = if paths.is_empty() { 0.0 } else { width(style) };
        for &p in &vertices {
            item.bounds.include(p);
        }
        item.bounds.pad((0.5 + w * 0.5) * self.unit);
        if let Some(&scope) = style.scopes.first() {
            self.scopes.push((motion, scope), owner);
        }
        let mut collect = |strip: &[usize], closed: bool| {
            let start = vertices[strip[0]];
            let mut a = start;
            for &index in &strip[1..] {
                let b = vertices[index];
                support(&mut self.lines, motion, owner, a, b);
                a = b;
            }
            if closed {
                support(&mut self.lines, motion, owner, a, start);
            }
        };
        for (face, _) in faces {
            collect(face, true);
        }
        for path in paths {
            collect(path, false);
            if !item.painted && paths.len() == 1 {
                let mut strip = path.clone();
                // Reverse the local samples if necessary to match offset strokes
                // even when one path was authored in the opposite direction.
                let last = strip.len() - 1;
                if vertices[strip[last]] < vertices[strip[0]] {
                    strip.reverse();
                }
                let origin = vertices[strip[0]];
                let radius = w * self.unit * 0.5;
                let start = Contact {
                    p: origin,
                    radius,
                    owner,
                };
                item.ends = Some([
                    start,
                    Contact {
                        p: vertices[strip[last]],
                        radius,
                        owner,
                    },
                ]);
                let signature = strip
                    .into_iter()
                    .map(|i| rounded(sub(vertices[i], origin)))
                    .collect();
                self.offsets.push((motion, signature), start);
            }
        }
        Ok(item)
    }

    fn link(
        &mut self,
        vm: &mut Vm,
        at: usize,
        parts: &mut Components,
        items: &[Item],
    ) -> Result<()> {
        for spans in &mut self.lines.groups {
            if spans.len() < 2 {
                continue;
            }
            sort_cost(vm, at, spans.len())?;
            let mut end = f64::NEG_INFINITY;
            let mut owner = spans[0].2;
            spans.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
            for &(lo, hi, i) in spans.iter() {
                if lo < end - 1e-9 {
                    parts.link(i, owner);
                }
                if hi > end {
                    end = hi;
                    owner = i;
                }
            }
        }
        for strokes in &mut self.offsets.groups {
            nearby(vm, at, parts, items, strokes)?;
        }
        for ids in &mut self.scopes.groups {
            attach(vm, at, parts, items, ids)?;
        }
        Ok(())
    }
}

// Invert the first affine basis exactly before rounding each coefficient to
// binary64. Nearly singular or reflected tracks must not imply false links.
fn inverse(first: &Matrix) -> Option<Matrix> {
    type Q = BigRational;
    let column = |v: V3| {
        Some([
            Q::from_float(v[0])?,
            Q::from_float(v[1])?,
            Q::from_float(v[2])?,
        ])
    };
    let cross = |a: &[Q; 3], b: &[Q; 3]| -> [Q; 3] {
        std::array::from_fn(|i| {
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);
            &a[j] * &b[k] - &a[k] * &b[j]
        })
    };
    let dot = |a: &[Q; 3], b: &[Q; 3]| &a[0] * &b[0] + &a[1] * &b[1] + &a[2] * &b[2];
    let [x, y, z, p] = [
        column(first[0])?,
        column(first[1])?,
        column(first[2])?,
        column(first[3])?,
    ];
    let rows = [cross(&y, &z), cross(&z, &x), cross(&x, &y)];
    let det = dot(&rows[0], &x);
    if det.is_zero() {
        return None;
    }
    let mut result = [[0.; 3]; 4];
    for (i, row) in rows.iter().enumerate() {
        for (j, c) in result.iter_mut().enumerate() {
            let n = if j == 3 {
                -dot(row, &p)
            } else {
                row[j].clone()
            };
            c[i] = (n / &det).to_f64().filter(|x| x.is_finite())?;
        }
    }
    Some(result)
}

fn signature(poses: &[Matrix]) -> Option<Vec<[[u64; 3]; 4]>> {
    let inverse = inverse(poses.first()?)?;
    poses[1..]
        .iter()
        .map(|pose| {
            let mut relative = inverse.map(|c| linear(pose, c));
            relative[3] = add(relative[3], pose[3]);
            if !relative.iter().flatten().all(|x| x.is_finite()) {
                return None;
            }
            Some(relative.map(|col| col.map(|x| key(round_decimal(x, 10)))))
        })
        .collect()
}

pub(super) fn pinned_shapes(scene: &Scene, styles: &[ShapeStyle]) -> HashSet<usize> {
    let mut pinned = HashSet::new();
    let Some(orbit) = &scene.orbit else {
        return pinned;
    };
    let view_moves = orbit.angle != 0. || !scene.cameras.is_empty() || !scene.lenses.is_empty();
    let mut groups = HashSet::new();
    for (i, (style, shape)) in styles.iter().zip(&scene.shapes).enumerate() {
        if style.panel.as_ref().is_some_and(|p| !p.content.is_empty())
            && (shape.motion.is_some() || view_moves)
        {
            pinned.insert(i);
            if let Some(group) = style.motion_group {
                groups.insert(group);
            }
        }
    }
    for (i, style) in styles.iter().enumerate() {
        if style.motion_group.is_some_and(|g| groups.contains(&g)) {
            pinned.insert(i);
        }
    }
    pinned
}

pub(super) fn links(
    vm: &mut Vm,
    scene: &Scene,
    styles: &[ShapeStyle],
    pinned: &HashSet<usize>,
) -> Result<HashMap<usize, usize>> {
    let n = scene.shapes.len();
    if scene.orbit.is_none() || n == pinned.len() {
        return Ok(HashMap::new());
    }
    let mut used = [false; 2];
    let mut needed = false;
    for (i, s) in scene.shapes.iter().enumerate() {
        if pinned.contains(&i) || s.paths.is_empty() && s.faces.is_empty() {
            continue;
        }
        let scope = s.motion.is_some() as usize;
        needed |= used[scope]
            || styles[i].motion_group.is_some()
            || !s.paths.is_empty() && !s.faces.is_empty();
        used[scope] = true;
    }
    if !needed {
        return Ok(HashMap::new());
    }
    let dist = if scene.lens.ortho {
        1.
    } else {
        distance(scene.camera.eye, scene.camera.target)
    };
    let mut contacts = Contacts {
        unit: dist / scene.lens.fx.max(scene.lens.fy),
        lines: Buckets::new(),
        offsets: Buckets::new(),
        scopes: Buckets::new(),
    };
    let mut parts = Components::new(n);
    let mut items = Vec::with_capacity(n);
    let mut parents = HashMap::new();
    let mut signatures = HashMap::new();
    let mut ids = HashMap::new();
    for (i, (shape, style)) in scene.shapes.iter().zip(styles).enumerate() {
        if pinned.contains(&i) {
            items.push(Item::default());
            continue;
        }
        let mut motion = 0;
        let mut track = None;
        if let Some(index) = shape.motion {
            let id = scene.motions[index].track;
            let poses = &scene.transforms[id];
            track = Some(poses.as_slice());
            if let Some(existing) = ids.get(&id) {
                motion = *existing
            } else {
                vm.charge(shape.at, 32 * poses.len(), 768 * poses.len())?;
                let fresh = ids.len() + 1;
                motion = match signature(poses) {
                    Some(sig) => *signatures.entry(sig).or_insert(fresh),
                    None => fresh,
                };
                ids.insert(id, motion);
            }
        }
        if let Some(parent) = style.motion_group {
            parts.link(i, *parents.entry(parent).or_insert(i));
        }
        items.push(contacts.collect(vm, shape, style, i, motion, track)?);
    }
    contacts.link(vm, scene.at, &mut parts, &items)?;
    let mut groups = vec![Vec::new(); n];
    for i in 0..n {
        if !pinned.contains(&i) {
            groups[parts.find(i)].push(i);
        }
    }
    let mut linked = HashMap::new();
    for (root, group) in groups.into_iter().enumerate() {
        for &i in &group {
            if group.len() > 1 || items[i].stroked_face {
                linked.insert(i, root);
            }
        }
    }
    Ok(linked)
}

// Only disconnected flat-painted islands with disjoint bounds get separate
// channel IDs. The emitter reassembles islands whose final clocks coincide.
pub(super) fn islands(
    vm: &mut Vm,
    scene: &Scene,
    styles: &[ShapeStyle],
    linked: &HashMap<usize, usize>,
    paints: &[Vec<String>],
) -> Result<(Option<Scene>, HashMap<usize, usize>)> {
    let mut scene_copy = None;
    let mut remap = HashMap::new();
    if scene.orbit.is_some() {
        for (i, (shape, style)) in scene.shapes.iter().zip(styles).enumerate() {
            if linked.contains_key(&i)
                || shape.kind != Kind::Mesh
                || style.panel.is_some()
                || style.clip_id.is_some()
                || !shape.paths.is_empty()
                || shape.faces.len() < 2
            {
                continue;
            }
            let Some(paint) = shape.faces[0].1 else {
                continue;
            };
            if paints[paint].len() != 1
                || paints[paint][0].contains("url(")
                || shape.faces.iter().any(|x| x.1 != Some(paint))
            {
                continue;
            }
            vm.charge(
                shape.at,
                shape.vertices.len() + shape.faces.len(),
                256 * shape.faces.len(),
            )?;
            let Some(roots) = face_islands(vm, shape)? else {
                continue;
            };
            let mut ids = HashMap::new();
            let copy = scene_copy.get_or_insert_with(|| scene.clone());
            for ((_, color), root) in copy.shapes[i].faces.iter_mut().zip(roots) {
                *color = Some(*ids.entry(root).or_insert_with(|| {
                    let id = paints.len() + remap.len();
                    remap.insert(id, paint);
                    id
                }));
            }
        }
    }
    Ok((scene_copy, remap))
}
