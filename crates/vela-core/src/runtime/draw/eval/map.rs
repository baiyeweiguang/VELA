//! An independent draw iteration maps captured inputs to a row. Reverse
//! dependencies select rows before evaluating any expressions. The change
//! list is based on the result, not merely on whether an input was read.
use super::*;
use crate::scene::{
    columns::{Directory, Page},
    Columns,
};
use std::collections::BTreeMap;

type Masks = BTreeMap<usize, u64>;
#[derive(Clone, Default)]
struct Readers {
    // Only conditional dependencies need a per-page reverse index.
    inputs: BTreeMap<u8, Arc<Masks>>,
}
impl Readers {
    fn invalidate(&self, changed: u128, work: &mut Work, part: usize) {
        for input in bits(changed) {
            if let Some(watches) = self.inputs.get(&(input as u8)) {
                for (&page, &mask) in watches.iter() {
                    work.sparse.entry(page).or_default()[part] |= mask;
                }
            }
        }
    }
    fn record(&mut self, page: usize, dirty: u64, touched: &[(usize, u128)], possible: u128) {
        for k in bits(possible & EXTERNAL) {
            let flag = 1u128 << k;
            let old = self
                .inputs
                .get(&(k as u8))
                .and_then(|m| m.get(&page))
                .copied()
                .unwrap_or(0);
            let mut mask = old & !dirty;
            for &(row, reads) in touched {
                if reads & flag != 0 {
                    mask |= 1 << row;
                }
            }
            if mask != old {
                let value = Arc::make_mut(self.inputs.entry(k as u8).or_default());
                if mask == 0 {
                    value.remove(&page);
                } else {
                    value.insert(page, mask);
                }
            }
        }
    }
}

pub(in crate::runtime::draw) struct MapMemo {
    columns: Arc<Columns>,
    geometry: Trace,
    style: Trace,
    paint: Digest,
    origin: usize,
}
fn style_key(
    draw: &Draw,
    regs: &Registers,
    inputs: &Inputs,
    slot: usize,
) -> (Digest, Dependencies, bool) {
    let mut key = Sha256::new();
    let mut deps = 0;
    let mut conditional = false;
    for r in [draw.fill, draw.stroke, draw.width, draw.pose.opacity] {
        key.update([r.is_some() as u8]);
        if let Some(i) = r {
            key.update(regs.code[i].code);
            deps |= regs.code[i].deps;
            conditional |= regs.code[i].conditional;
        }
    }
    for i in bits(deps & !EXTERNAL & !(1u128 << slot)) {
        key.update(inputs[i].bits().to_le_bytes());
    }
    (key.finalize().into(), deps, conditional)
}
// Coordinates and appearance invalidate independently. Track the reads of
// each selected arm, even when its computed value equals the previous one.
struct Trace {
    readers: Readers,
    guard: Box<[u64]>,
}
impl Trace {
    fn prepare(
        prior: Option<(&Trace, usize)>,
        deps: Dependencies,
        inputs: &Inputs,
        len: usize,
        work: &mut Work,
        part: usize,
        conditional: bool,
    ) -> Self {
        let guard = cache::values(deps & EXTERNAL, inputs).collect::<Box<[_]>>();
        let mut readers = Readers::default();
        let mut start = 0;
        if let Some((old, previous)) = prior {
            start = previous;
            readers = old.readers.clone();
            if len < previous {
                for watches in readers.inputs.values_mut() {
                    Arc::make_mut(watches).retain(|i, m| {
                        let left = len.saturating_sub(*i * BATCH).min(BATCH);
                        if left == 0 {
                            return false;
                        }
                        *m &= u64::MAX >> (BATCH - left);
                        *m != 0
                    });
                }
            }
            let mut changed = 0;
            for (k, (before, after)) in
                bits(deps & EXTERNAL).zip(old.guard.iter().zip(guard.iter()))
            {
                if before != after {
                    changed |= 1u128 << k;
                }
            }
            if conditional {
                readers.invalidate(changed, work, part);
            } else if changed != 0 {
                start = 0;
            }
        }
        work.start[part] = start;
        Self { readers, guard }
    }
}

// Each output may have a contiguous tail (new rows, cold evaluation or
// changed unconditional inputs). Merge that tail with sparse branch reads
// in draw order, without allocating a map entry per page of a full frame.
const GEOMETRY: usize = 0;
const STYLE: usize = 1;

#[derive(Default)]
struct Work {
    start: [usize; 2],
    sparse: BTreeMap<usize, [u64; 2]>,
}

impl Work {
    fn pages(&self, len: usize) -> impl Iterator<Item = (usize, [u64; 2])> + '_ {
        let first = self.start[0].min(self.start[1]);
        let split = if first < len {
            first / BATCH
        } else {
            len.div_ceil(BATCH)
        };
        self.sparse
            .range(..split)
            .map(|(&p, &m)| (p, m))
            .chain((split..len.div_ceil(BATCH)).map(move |p| {
                let base = p * BATCH;
                let last = (len - base).min(BATCH);
                let mut masks = self.sparse.get(&p).copied().unwrap_or_default();
                for (mask, start) in masks.iter_mut().zip(self.start) {
                    let lo = start.saturating_sub(base);
                    if lo < last {
                        *mask |= (u64::MAX << lo) & (u64::MAX >> (BATCH - last));
                    }
                }
                (p, masks)
            }))
    }
}

impl Machine<'_> {
    pub(super) fn map(
        &mut self,
        slot: usize,
        range: std::ops::Range<i64>,
        draw: &Draw,
        at: usize,
        nodes: &mut Nodes,
    ) -> Result<()> {
        if range.is_empty() {
            return Ok(());
        }
        let port = &draw.geometry;
        let len = (range.end - range.start) as usize;
        let indexed = port.deps & (1u128 << slot) != 0;
        let (paint, style_deps, style_conditional) =
            style_key(draw, &self.regs, &self.inputs, slot);
        let geom_conditional = port.args.iter().any(|&r| self.regs.code[r].conditional);
        let mut work = Work::default();
        let retention = self.cache.retention(draw, indexed, len, style_deps);
        let (key, prior) = self.cache.map(port, slot, range.start, &self.inputs);
        let old = prior.as_deref().filter(|_| retention.weight.is_some());
        let previous = old.map_or(0, |o| o.columns.len());
        let mut coords = Trace::prepare(
            old.map(|o| (&o.geometry, previous)),
            port.deps,
            &self.inputs,
            len,
            &mut work,
            GEOMETRY,
            geom_conditional,
        );
        let mut style = Trace::prepare(
            old.filter(|o| o.paint == paint && o.origin == at)
                .map(|o| (&o.style, previous)),
            style_deps,
            &self.inputs,
            len,
            &mut work,
            STYLE,
            style_conditional,
        );
        let mut geometry_work = 0;
        let mut geometry_pages = 0;
        let mut visited = 0;
        self.counts.specialized += len as u64;
        self.nodes_left -= len;
        self.remaining -= len * 2;
        let mut changes = Vec::new();
        let parent = old.filter(|_| previous == len).map(|o| o.columns.id());
        let mut pages = old.map_or_else(Directory::default, |o| o.columns.pages.clone());
        let mut scratch = Scratch::new(slot, range.end);
        let feedback =
            if work.start[GEOMETRY] < len || work.sparse.values().any(|m| m[GEOMETRY] != 0) {
                self.cache.feedback(port)
            } else {
                None
            };
        let mut touched = Vec::new();
        let mut styled = Vec::new();
        if len < previous {
            pages.truncate(len.div_ceil(BATCH));
        }
        let invariant_style = style_deps & (1u128 << slot) == 0;
        let mut broadcast = None;
        for (page, [geometry, appearance]) in work.pages(len) {
            let rows = geometry | appearance;
            geometry_work += geometry.count_ones() as usize;
            geometry_pages += usize::from(geometry != 0);
            visited += rows.count_ones() as usize;
            self.regs.cancel.check()?;
            let base = page * BATCH;
            let prior = old
                .filter(|_| base < previous)
                .map(|o| o.columns.pages.page(page));
            // Full, uniform pages need no per-row memo, conditional read
            // masks or style updates. The first cold page establishes the
            // material in source order. Reuse only complete prior pages.
            if geometry == u64::MAX
                && indexed
                && !retention.individual
                && invariant_style
                && !style_conditional
                && !geom_conditional
                && self.region.is_none()
            {
                let material = match prior {
                    None if appearance == u64::MAX => broadcast.map(|(m, _)| m),
                    Some(p) if appearance == 0 && base + BATCH <= previous => p.uniform_material(),
                    _ => None,
                };
                if let (Some(f), Some(material)) = (feedback.as_ref(), material) {
                    let start = range.start + base as i64;
                    self.advance(slot, start);
                    if let Some(next) = f.page(
                        port,
                        &self.inputs,
                        &mut scratch,
                        &mut self.counts,
                        material,
                        at,
                    ) {
                        let changed = prior.map_or(u64::MAX, |p| next.coordinate_changes(p));
                        let built = u64::from(changed.count_ones());
                        self.counts.built += built;
                        self.counts.bytes += built * (port.args.len() * 8) as u64;
                        self.counts.hits += BATCH as u64 - built;
                        if changed != 0 {
                            pages.put(page, Arc::new(next), 0);
                            if parent.is_some() {
                                changes.extend(bits(changed.into()).map(|i| base + i));
                            }
                        }
                        self.advance(slot, start + BATCH as i64 - 1);
                        continue;
                    }
                }
            }
            let mut next = None;
            styled.clear();
            touched.clear();
            for offset in bits(rows.into()) {
                let index = base + offset;
                self.advance(slot, range.start + index as i64);
                let existing = prior.filter(|_| index < previous);
                let mut update = None;
                if geometry & (1 << offset) != 0 {
                    let mut sample = |counts: &mut Counters| {
                        if let Some(args) = feedback.as_ref().and_then(|f| {
                            f.try_run(port, self.regs.code, &self.inputs, &mut scratch, counts)
                        }) {
                            return Ok((args, port.deps));
                        }
                        self.regs.arguments(port, &self.inputs)
                    };
                    let direct = indexed
                        && (!retention.individual
                            || port.deps & 1 != 0
                            || feedback.as_ref().is_some_and(|f| f.active()));
                    let (args, reads, handle) = if direct {
                        let (args, reads) = sample(&mut self.counts)?;
                        (args, reads, None)
                    } else {
                        let row = self.cache.geometry(
                            port,
                            &self.inputs,
                            at,
                            &mut self.counts,
                            sample,
                        )?;
                        (row.args, row.reads, Some(row.geometry))
                    };
                    if geom_conditional && retention.weight.is_some() {
                        touched.push((offset, reads));
                    }
                    if existing
                        .is_some_and(|p| p.args(offset).map(f64::to_bits) == args.map(f64::to_bits))
                    {
                        if direct {
                            self.counts.hits += 1;
                        }
                    } else {
                        let mut handle = handle;
                        if direct {
                            let g = port.shape.geometry(args);
                            g.validate(at)?;
                            self.counts.built += 1;
                            self.counts.bytes += (port.args.len() * 8) as u64;
                            if retention.individual {
                                handle = Some(Arc::new(g));
                            }
                        }
                        update = Some((args, handle));
                    }
                }
                let material = if appearance & (1 << offset) != 0 {
                    let (m, reads) = match broadcast {
                        Some(value) => value,
                        None => {
                            let value = self.material(draw, at)?;
                            if invariant_style {
                                broadcast = Some(value);
                            }
                            value
                        }
                    };
                    if style_conditional && retention.weight.is_some() {
                        styled.push((offset, reads));
                    }
                    Some(m)
                } else {
                    None
                };
                let replace = material.is_some_and(|m| {
                    existing.is_none_or(|p| p.material(offset) != m)
                        || old.is_some_and(|o| o.origin != at)
                });
                if update.is_some() || replace {
                    let data = next.get_or_insert_with(|| {
                        prior.map_or_else(
                            || {
                                Page::new(
                                    port.shape,
                                    update.as_ref().unwrap().0,
                                    material.unwrap(),
                                    at,
                                )
                            },
                            |p| (**p).clone(),
                        )
                    });
                    if let Some((args, handle)) = update {
                        data.put_geometry(offset, port.shape, args, handle);
                    }
                    if let Some(mat) = material {
                        data.put_material(offset, mat, at);
                    }
                    if parent.is_some() {
                        changes.push(index);
                    }
                }
            }
            if !touched.is_empty() {
                coords.readers.record(page, geometry, &touched, port.deps);
            }
            if !styled.is_empty() {
                style.readers.record(page, appearance, &styled, style_deps);
            }
            if let Some(next) = next {
                pages.put(page, Arc::new(next), 0);
            }
        }
        self.regs.cancel.check()?;
        self.counts.columns += (len.div_ceil(BATCH) - geometry_pages) as u64;
        self.counts.hits += (len - geometry_work) as u64;
        self.counts.affected += visited as u64;
        self.skipped.steps += (len - visited) * 2;
        self.skipped.nodes += len - visited;
        self.counts.changed += if parent.is_some() { changes.len() } else { len } as u64;
        let columns = match old {
            Some(o) if parent.is_some() && changes.is_empty() => o.columns.clone(),
            _ => Columns::seal(pages, len, parent, changes),
        };
        if let Some(weight) = retention.weight {
            self.cache.publish(
                key,
                MapMemo {
                    columns: columns.clone(),
                    geometry: coords,
                    style,
                    paint,
                    origin: at,
                },
                weight,
            );
        }
        nodes.append(columns);
        Ok(())
    }
}
