//! Locate visibility events between authored poses without running the VM again.
//! Samples use integer indices into a shared arena. Linked channels reuse a
//! subdivision tree but each assembly chooses its own stopping depth.
use super::{
    assembly,
    interpolation::*,
    workers::{sample, FramePool},
    *,
};
use crate::{Result, Vm};
use indexmap::{IndexMap, IndexSet};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(super) struct Key {
    pub shape: usize,
    pub channel: &'static str,
    pub paint: Paint,
}

#[derive(Clone, Copy, Eq, PartialEq, Hash)]
enum Owner {
    Assembly(usize),
    Single(Key),
}

pub(super) struct Track {
    pub key: Key,
    pub clock: Option<Clock>,
    pub linear: bool,
    pub shared: bool,
    pub values: Vec<Option<Payload>>,
    pub visible: Vec<bool>,
}

type Table = IndexMap<Key, Entry>;

fn table(frame: Frame, styles: &[ShapeStyle]) -> Table {
    frame
        .entries
        .into_iter()
        .map(|mut e| {
            // Plane receivers may be split differently at a seam. Only actual
            // occluder identities belong in their visibility signature.
            if e.channel == "surface" && styles[e.shape].receiver {
                for entry in &mut e.trace {
                    entry[3] = 0;
                }
                e.trace.sort_unstable();
                e.trace.dedup();
            }
            (
                Key {
                    shape: e.shape,
                    channel: e.channel,
                    paint: e.paint,
                },
                e,
            )
        })
        .collect()
}

fn get(data: &Table, key: Key) -> Option<&Payload> {
    data.get(&key).map(|e| &e.payload)
}
fn trace(data: &Table, key: Key) -> &[[i64; 4]] {
    data.get(&key).map_or(&[], |e| &e.trace)
}

#[derive(Clone, Copy)]
struct Span {
    i: usize,
    lo: f64,
    hi: f64,
    left: usize,
    right: usize,
    parent: Option<usize>,
    center: Option<usize>,
    children: Option<[usize; 2]>,
}

impl Span {
    fn mid(self) -> f64 {
        (self.lo + self.hi) * 0.5
    }
    fn split(self, id: usize, center: usize) -> [Self; 2] {
        let half = Self {
            parent: Some(id),
            center: None,
            children: None,
            ..self
        };
        [
            Self {
                hi: self.mid(),
                right: center,
                ..half
            },
            Self {
                lo: self.mid(),
                left: center,
                ..half
            },
        ]
    }
}

type Events = BTreeMap<(usize, u64), usize>;

#[derive(Default)]
struct Plan {
    pinned: HashSet<usize>,
    linked: HashMap<usize, usize>,
    islands: HashMap<usize, usize>,
    individual: HashSet<Key>,
    seen: IndexSet<Key>,
    frames: Vec<Table>,
    spans: Vec<Span>,
    failed: HashMap<Owner, HashMap<usize, bool>>,
    events: IndexMap<Key, Events>,
}

impl Plan {
    fn owner(&self, k: Key) -> Option<Owner> {
        if k.paint.is_some_and(|id| self.islands.contains_key(&id)) || self.individual.contains(&k)
        {
            Some(Owner::Single(k))
        } else {
            self.linked.get(&k.shape).copied().map(Owner::Assembly)
        }
    }

    fn watch(&mut self, n: usize) {
        for frames in self.frames[..=n].windows(2) {
            for (&key, e) in &frames[0] {
                if !e.trace.is_empty()
                    && !self.pinned.contains(&key.shape)
                    && self.owner(key).is_none()
                    && frames[1].contains_key(&key)
                    && e.trace != trace(&frames[1], key)
                    && same_signature(Some(&e.payload), get(&frames[1], key))
                {
                    self.individual.insert(key);
                }
            }
        }
    }

    fn align(
        &self,
        vm: &mut Vm,
        scene: &Scene,
        left: &Table,
        pose: &mut Table,
        right: Option<&Table>,
    ) -> Result<()> {
        for (&key, entry) in pose {
            if key.channel != "surface" || self.owner(key).is_none() {
                continue;
            }
            let Payload::Path(path) = &mut entry.payload else {
                continue;
            };
            if !path.ends_with('Z') || path.contains('A') {
                continue;
            }
            let reference = if entry.trace != trace(left, key) {
                right.unwrap_or(left)
            } else {
                left
            };
            if let Some(Payload::Path(previous)) = get(reference, key) {
                if entry.trace == trace(reference, key) {
                    align_ring(vm, scene.shapes[key.shape].at, path, previous)?;
                }
            }
        }
        Ok(())
    }

    fn check(
        &mut self,
        vm: &mut Vm,
        scene: &Scene,
        clock: &Clock,
        id: usize,
        center: usize,
    ) -> Result<(bool, bool)> {
        let span = self.spans[id];
        self.spans[id].center = Some(center);
        let (left, mid, right) = (
            &self.frames[span.left],
            &self.frames[center],
            &self.frames[span.right],
        );
        let count = left.len() + mid.len() + right.len();
        vm.charge(scene.at, count, count * 64)?;
        let keys: IndexSet<_> = left
            .keys()
            .chain(mid.keys())
            .chain(right.keys())
            .copied()
            .collect();
        let (mut before, mut after, mut failed) = (false, false, false);
        for key in keys {
            let (a, b, c) = (get(left, key), get(mid, key), get(right, key));
            if let Some(owner) = self.owner(key) {
                if b.is_some() {
                    self.seen.insert(key);
                }
                let temporary = a.is_none() == c.is_none() && a.is_none() != b.is_none();
                let cuts = self.failed.entry(owner).or_default();
                if cuts.contains_key(&id) && !temporary {
                    continue;
                }
                if temporary
                    || trace(left, key) != trace(mid, key)
                    || trace(mid, key) != trace(right, key)
                    || !interpolates(vm, scene.shapes[key.shape].at, a, b, c, 0.5)?
                {
                    cuts.insert(id, temporary);
                    let mut parent = span.parent;
                    while let Some(p) = parent {
                        if cuts.contains_key(&p) {
                            break;
                        }
                        cuts.insert(p, false);
                        parent = self.spans[p].parent;
                    }
                    failed = true;
                }
            } else if !self.pinned.contains(&key.shape) && !(a == b && b == c) {
                let stationary = clock.angle == 0.
                    && scene.cameras.is_empty()
                    && scene.lenses.is_empty()
                    && scene.shapes[key.shape].motion.is_none();
                let (ab, bc) = (same_signature(a, b), same_signature(b, c));
                if ab && bc && !(stationary && (a == b || b == c || a == c)) {
                    continue;
                }
                before |= !ab || stationary && a != b;
                after |= !bc || stationary && b != c;
                let entries = self.events.entry(key).or_default();
                for (time, frame) in [
                    (span.lo, span.left),
                    (span.mid(), center),
                    (span.hi, span.right),
                ] {
                    if clock.time(span.i) < time && time < clock.time(span.i + 1) {
                        entries.insert((span.i, time.to_bits()), frame);
                    }
                }
            }
        }
        Ok((before || failed, after || failed))
    }

    fn refine(
        &mut self,
        vm: &mut Vm,
        scene: &Scene,
        styles: &[ShapeStyle],
        clock: &Clock,
        pool: &FramePool,
        cost: (usize, usize),
    ) -> Result<()> {
        if self.linked.is_empty() && !scene.shapes.iter().any(|s| !s.faces.is_empty()) {
            return Ok(());
        }
        if clock.angle == 0.
            && scene.cameras.is_empty()
            && scene.lenses.is_empty()
            && scene.motions.is_empty()
        {
            return Ok(());
        }
        let n = clock.samples;
        self.watch(n);
        if self.pinned.len() == scene.shapes.len() {
            return Ok(());
        }
        // Limit speculative work independently of the caller's limits. Avoid
        // refining a prefix at the expense of later intervals.
        let mut probes = 2048
            .min((8_000_000u64 * n as u64 / cost.0.max(1) as u64) as usize)
            .min((128_000_000u64 * n as u64 / cost.1.max(1) as u64) as usize);
        let mut todo: Vec<_> = (0..n)
            .filter(|&i| clock.time(i) < clock.time(i + 1))
            .collect();
        if todo.is_empty() || todo.len() > probes {
            return Ok(());
        }
        for i in 1..=n {
            let mut next = std::mem::take(&mut self.frames[i]);
            self.align(vm, scene, &self.frames[i - 1], &mut next, None)?;
            self.frames[i] = next;
        }
        // Reuse a single topology throughout refinement. Only the interpolated
        // cameras, lenses and shared transform tables change between batches.
        let mut sub = scene.clone();
        sub.dynamic = true;
        while !todo.is_empty() && todo.len() <= probes {
            sub.cameras.clear();
            sub.lenses.clear();
            for track in &mut sub.transforms {
                track.clear()
            }
            let mut candidates = Vec::new();
            for id in todo.drain(..) {
                let span = self.spans[id];
                let mid = span.mid();
                if !(span.lo < mid && mid < span.hi) {
                    continue;
                }
                let f = (mid - clock.time(span.i)) / (clock.time(span.i + 1) - clock.time(span.i));
                let size = scene.shapes.len();
                vm.charge(scene.at, 32 + 8 * size, 768 + 384 * size)?;
                if let Some((camera, lens, poses)) = scene.mix(span.i, f, clock.angle * mid) {
                    sub.cameras.push(camera);
                    sub.lenses.push(lens);
                    for (track, m) in sub.transforms.iter_mut().zip(poses) {
                        track.push(m);
                    }
                    candidates.push(id);
                }
            }
            if candidates.is_empty() {
                break;
            }
            probes -= candidates.len();
            // A one-probe batch retains the same two-sample accounting.
            if candidates.len() == 1 {
                sub.cameras.push(sub.cameras[0]);
                sub.lenses.push(sub.lenses[0]);
                for track in &mut sub.transforms {
                    track.push(track[0]);
                }
            }
            sub.orbit = Some(Orbit {
                angle: 0.,
                rotations: vec![(0., 1.); sub.cameras.len() - 1],
            });
            let batch = sample(vm, &sub, pool).map_err(|mut err| {
                if let Some(i) = err.frame {
                    let span = self.spans[candidates[i.min(candidates.len() - 1)]];
                    err.frame = Some(span.i);
                    err.details
                        .insert("refinement_time".into(), span.mid().into());
                    err.details
                        .insert("interval_end_frame".into(), (span.i + 1).into());
                }
                err
            })?;
            vm.render_stats.refinement_frames += batch.frames.len();
            for (id, probe) in candidates.into_iter().zip(batch.frames) {
                let span = self.spans[id];
                let mut probe = table(probe, styles);
                self.align(
                    vm,
                    scene,
                    &self.frames[span.left],
                    &mut probe,
                    Some(&self.frames[span.right]),
                )?;
                let center = self.frames.len();
                self.frames.push(probe);
                let (before, after) = self.check(vm, scene, clock, id, center)?;
                let children = [self.spans.len(), self.spans.len() + 1];
                self.spans[id].children = Some(children);
                self.spans.extend(span.split(id, center));
                if span.hi - span.lo > 1. / 2048. {
                    let broad = span.hi - span.lo > 1. / 64.;
                    if broad || before {
                        todo.push(children[0])
                    }
                    if broad || after {
                        todo.push(children[1])
                    }
                }
            }
        }
        Ok(())
    }

    fn smooth(
        &self,
        vm: &mut Vm,
        scene: &Scene,
        members: &[Key],
        start: (f64, usize),
        samples: &[(f64, usize)],
        runs: &mut Vec<(f64, usize, bool)>,
    ) -> Result<()> {
        let Some(&(hi, b)) = samples.last() else {
            return Ok(());
        };
        let (lo, a) = start;
        let at = scene.shapes[members[0].shape].at;
        let mut fits = samples.len() > 2;
        if fits {
            'test: for &(time, pose) in &samples[..samples.len() - 1] {
                for &k in members {
                    if !interpolates(
                        vm,
                        at,
                        get(&self.frames[a], k),
                        get(&self.frames[pose], k),
                        get(&self.frames[b], k),
                        (time - lo) / (hi - lo),
                    )? {
                        fits = false;
                        break 'test;
                    }
                }
            }
        }
        if fits {
            runs.push((hi, b, true));
        } else {
            runs.extend(
                samples
                    .iter()
                    .skip(1)
                    .step_by(2)
                    .map(|&(time, pose)| (time, pose, true)),
            );
        }
        Ok(())
    }

    fn shared(
        &self,
        vm: &mut Vm,
        scene: &Scene,
        clock: &Clock,
        owner: Owner,
        members: &[Key],
    ) -> Result<(Clock, Vec<usize>, bool)> {
        let mut runs = Vec::new();
        let mut smooth = Vec::new();
        let mut todo = Vec::new();
        let cuts = self.failed.get(&owner);
        for i in 0..clock.samples {
            let mut start = (clock.time(i), i);
            todo.push(i);
            while let Some(id) = todo.pop() {
                let span = self.spans[id];
                let failed = cuts.and_then(|c| c.get(&id));
                if let Some(&temporary) = failed {
                    if let Some([l, r]) = span.children {
                        if temporary
                            || self.spans[l].center.is_some()
                            || self.spans[r].center.is_some()
                        {
                            todo.extend([r, l]);
                            continue;
                        }
                    }
                }
                if let (Some(center), None) = (span.center, failed) {
                    smooth.extend([(span.mid(), center), (span.hi, span.right)]);
                } else {
                    self.smooth(vm, scene, members, start, &smooth, &mut runs)?;
                    runs.push((span.hi, span.right, false));
                    start = (span.hi, span.right);
                    smooth.clear();
                }
            }
            self.smooth(vm, scene, members, start, &smooth, &mut runs)?;
            smooth.clear();
        }
        vm.charge(
            scene.shapes[members[0].shape].at,
            runs.len() * members.len(),
            runs.len() * (128 + 16 * members.len()),
        )?;
        let linear = runs.iter().any(|s| s.2);
        let mut times = vec![clock.time(0)];
        let mut indices = vec![0];
        for (t, index, safe) in runs {
            if linear && !safe && times[times.len() - 1] < t {
                times.push(t);
                indices.push(indices[indices.len() - 1]);
            }
            times.push(t);
            indices.push(index);
        }
        let aligned = if !linear || indices.len() != clock.samples + 1 {
            clock.aligned(times)
        } else if vm.options.optimization == 2 {
            clock.expanded(times)
        } else {
            clock.clone()
        };
        Ok((aligned, indices, linear))
    }

    fn expanded(
        &self,
        vm: &mut Vm,
        at: usize,
        key: Key,
        clock: &Clock,
        events: &Events,
    ) -> Result<(Clock, Vec<usize>)> {
        let n = clock.samples + 1;
        vm.charge(
            at,
            events.len() * contours::bit_width(events.len()),
            160 * (events.len() + n),
        )?;
        let mut times = Vec::new();
        let mut indices = Vec::new();
        let mut rows = events.iter().peekable();
        for i in 0..n {
            times.push(clock.time(i));
            indices.push(i);
            let mut prev = i;
            while let Some((&(id, t), &pose)) = rows.next_if(|e| e.0 .0 == i) {
                let next = rows.peek().filter(|e| e.0 .0 == id).map_or(i + 1, |e| *e.1);
                let a = get(&self.frames[prev], key);
                let b = get(&self.frames[pose], key);
                let c = get(&self.frames[next], key);
                if !same_signature(a, b)
                    || !same_signature(b, c)
                    || (a == b) != (b == c)
                    || (a == c && a != b)
                {
                    times.push(f64::from_bits(t));
                    indices.push(pose);
                }
                prev = pose;
            }
        }
        Ok((clock.expanded(times), indices))
    }

    fn tracks(
        self,
        vm: &mut Vm,
        scene: &Scene,
        clock: Option<&Clock>,
        styles: &[ShapeStyle],
    ) -> Result<Vec<Track>> {
        let n = clock.map_or(1, |c| c.samples + 1);
        let mut keys = IndexSet::new();
        for data in &self.frames[..n] {
            keys.extend(data.keys().copied());
        }
        keys.extend(self.events.keys().copied());
        keys.extend(self.seen.iter().copied());
        let mut shared = HashMap::new();
        if let Some(clock) = clock {
            let mut groups: IndexMap<Owner, Vec<Key>> = IndexMap::new();
            for &key in &keys {
                if let Some(owner) = self.owner(key) {
                    groups.entry(owner).or_default().push(key);
                }
            }
            for (owner, members) in groups {
                shared.insert(owner, self.shared(vm, scene, clock, owner, &members)?);
            }
        }
        let mut tracks: Vec<Track> = Vec::new();
        let mut matching: HashMap<_, usize> = HashMap::new();
        for mut key in keys {
            if key.channel == "stroke"
                && styles[key.shape]
                    .style
                    .get("stroke")
                    .is_some_and(|v| v == "none")
            {
                continue;
            }
            let at = scene.shapes[key.shape].at;
            let owner = self.owner(key);
            let (timing, indices, linear) =
                if let Some((clock, ids, linear)) = owner.and_then(|owner| shared.get(&owner)) {
                    (Some(clock.clone()), ids.clone(), *linear)
                } else {
                    let linear = clock.is_some() && !self.pinned.contains(&key.shape);
                    if let (Some(clock), Some(events)) = (clock, self.events.get(&key)) {
                        let (expanded, ids) = self.expanded(vm, at, key, clock, events)?;
                        (Some(expanded), ids, linear)
                    } else {
                        (clock.cloned(), (0..n).collect(), linear)
                    }
                };
            if !indices.iter().any(|&i| self.frames[i].contains_key(&key)) {
                continue;
            }
            vm.charge(at, n, n * 24)?;
            let visible = self.frames[..n]
                .iter()
                .map(|frame| frame.contains_key(&key))
                .collect();
            let values: Vec<_> = indices
                .iter()
                .map(|&i| get(&self.frames[i], key).cloned())
                .collect();
            if let Some(&paint) = key.paint.and_then(|id| self.islands.get(&id)) {
                key.paint = Some(paint);
                let ticks = timing
                    .as_ref()
                    .map(|c| c.times.iter().map(|t| t.to_bits()).collect::<Vec<_>>());
                if let Some(&index) = matching.get(&(key, ticks.clone(), linear)) {
                    let first = &mut tracks[index];
                    for (dest, src) in first.values.iter_mut().zip(values) {
                        if let Some(Payload::Path(piece)) = src {
                            if let Some(Payload::Path(path)) = dest {
                                path.push_str(&piece);
                            } else {
                                *dest = Some(Payload::Path(piece));
                            }
                        }
                    }
                    continue;
                }
                matching.insert((key, ticks, linear), tracks.len());
            }
            tracks.push(Track {
                key,
                clock: timing,
                linear,
                shared: owner.is_some(),
                values,
                visible,
            });
        }
        tracks.sort_by_key(|t| t.key.shape);
        Ok(tracks)
    }
}

pub(super) fn project(
    vm: &mut Vm,
    scene: &Scene,
    styles: &[ShapeStyle],
    paints: &[Vec<String>],
    clock: Option<&Clock>,
) -> Result<Vec<Track>> {
    let pinned = assembly::pinned_shapes(scene, styles);
    let linked = assembly::links(vm, scene, styles, &pinned)?;
    let (copy, islands) = assembly::islands(vm, scene, styles, &linked, paints)?;
    let scene = copy.as_ref().unwrap_or(scene);
    let pool = FramePool::new(vm.options.jobs)?;
    let (steps, allocated) = (vm.steps, vm.allocated);
    vm.render_stats.scenes += 1;
    let rendered = sample(vm, scene, &pool)?;
    vm.render_stats.frames += rendered.frames.len();
    let cost = (vm.steps - steps, vm.allocated - allocated);
    let continuous = rendered.frames.iter().all(|f| f.continuous);
    let mut plan = Plan {
        pinned,
        linked,
        islands,
        ..Plan::default()
    };
    plan.frames = rendered
        .frames
        .into_iter()
        .map(|f| table(f, styles))
        .collect();
    // Keep an independent closing pose for the incoming edge of closed orbits.
    if rendered.frame_refs.len() > plan.frames.len() {
        plan.frames.push(plan.frames[0].clone());
    }
    if let Some(clock) = clock {
        plan.spans = (0..clock.samples)
            .map(|i| Span {
                i,
                lo: clock.time(i),
                hi: clock.time(i + 1),
                left: i,
                right: i + 1,
                parent: None,
                center: None,
                children: None,
            })
            .collect();
        if !continuous || !plan.linked.is_empty() {
            plan.refine(vm, scene, styles, clock, &pool, cost)?;
        }
    }
    plan.tracks(vm, scene, clock, styles)
}
