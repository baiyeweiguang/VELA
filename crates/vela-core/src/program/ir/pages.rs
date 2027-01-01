//! A persistent vector of statement pages. Operands and locations inside a
//! page never change. Editing a leaf copies the tree spine and shifts suffix
//! subtrees by one pair of Unicode/UTF-8 displacements. The interpreter and
//! the serializer can still request a flat view with exact source locations.
use super::*;
use crate::frontend;
use std::sync::OnceLock;
use vela_stdlib::vector::Stats;

pub(crate) const PAGE: usize = 64;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Shift {
    pub bytes: isize,
    pub scalars: isize,
}

#[derive(Clone, Debug)]
pub(crate) struct Tree {
    delta: Shift,
    size: usize,
    node: Arc<Fork>,
}

#[derive(Debug)]
enum Fork {
    Leaf(Page),
    Branch(Tree, Tree),
}

impl Tree {
    pub(crate) fn new(items: Vec<Page>) -> Self {
        fn split(n: usize, items: &mut std::vec::IntoIter<Page>) -> Tree {
            let node = if n == 1 {
                Fork::Leaf(items.next().unwrap())
            } else {
                Fork::Branch(split(n / 2, items), split(n - n / 2, items))
            };
            Tree {
                node: Arc::new(node),
                size: n,
                delta: Shift::default(),
            }
        }
        assert!(!items.is_empty());
        split(items.len(), &mut items.into_iter())
    }
    pub(crate) fn len(&self) -> usize {
        self.size
    }

    fn shifted(&self, by: Shift) -> Self {
        let mut copy = self.clone();
        copy.delta.bytes += by.bytes;
        copy.delta.scalars += by.scalars;
        copy
    }

    /// The replacement already has locations in the current source.
    pub(crate) fn replace(&self, index: usize, item: Page, suffix: Shift) -> Self {
        let node = match &*self.node {
            Fork::Leaf(_) => {
                assert_eq!(index, 0);
                Fork::Leaf(item)
            }
            Fork::Branch(l, r) => {
                let l = l.shifted(self.delta);
                let r = r.shifted(self.delta);
                if index < l.size {
                    Fork::Branch(l.replace(index, item, suffix), r.shifted(suffix))
                } else {
                    Fork::Branch(l.clone(), r.replace(index - l.size, item, suffix))
                }
            }
        };
        Self {
            node: Arc::new(node),
            size: self.size,
            delta: Shift::default(),
        }
    }

    pub(crate) fn get(&self, mut index: usize) -> (&Page, Shift) {
        let mut view = self;
        let mut by = Shift::default();
        loop {
            by.bytes += view.delta.bytes;
            by.scalars += view.delta.scalars;
            match &*view.node {
                Fork::Leaf(p) => {
                    assert_eq!(index, 0);
                    return (p, by);
                }
                Fork::Branch(l, r) => {
                    if index < l.size {
                        view = l;
                    } else {
                        index -= l.size;
                        view = r;
                    }
                }
            }
        }
    }
}

#[derive(Debug)]
pub(crate) struct Page {
    pub items: Box<[Stmt]>,
    ends: Box<[usize]>,
}

#[derive(Debug)]
pub(crate) struct Paged {
    pub id: u64,
    pub parent: Option<u64>,
    pub pages: Tree,
    pub changed: Box<[(usize, Shift)]>,
    pub len: usize,
    flat: OnceLock<List<Stmt>>,
}

#[derive(Clone, Debug, Default)]
pub struct Statements {
    dense: List<Stmt>,
    paged: Option<Arc<Paged>>,
}

impl Statements {
    pub fn len(&self) -> usize {
        self.paged
            .as_ref()
            .map_or_else(|| self.dense.len(), |p| p.len)
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn as_slice(&self) -> &[Stmt] {
        self
    }
}

impl Deref for Statements {
    type Target = [Stmt];
    fn deref(&self) -> &[Stmt] {
        let Some(p) = &self.paged else {
            return &self.dense;
        };
        p.flat.get_or_init(|| {
            let mut out = Vec::with_capacity(p.len);
            for i in 0..p.pages.len() {
                let (page, by) = p.pages.get(i);
                out.extend(page.items.iter().map(|s| shift(s, by)));
            }
            out.into()
        })
    }
}

fn shift(s: &Stmt, by: Shift) -> Stmt {
    if by.bytes == 0 && by.scalars == 0 {
        s.clone()
    } else {
        s.relocated(
            s.at.checked_add_signed(by.scalars).unwrap(),
            s.byte.checked_add_signed(by.bytes).unwrap(),
        )
    }
}

impl Serialize for Statements {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let Some(p) = &self.paged else {
            return self.dense.serialize(s);
        };
        // Streaming an archive must not populate the snapshot's flat view.
        let mut seq = s.serialize_seq(Some(p.len))?;
        for i in 0..p.pages.len() {
            let (page, by) = p.pages.get(i);
            for stmt in &page.items {
                if by.bytes == 0 && by.scalars == 0 {
                    seq.serialize_element(stmt)?;
                } else {
                    seq.serialize_element(&shift(stmt, by))?;
                }
            }
        }
        seq.end()
    }
}
impl<'de> Deserialize<'de> for Statements {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Self {
            dense: List::deserialize(d)?,
            paged: None,
        })
    }
}
impl<'a> IntoIterator for &'a Statements {
    type Item = &'a Stmt;
    type IntoIter = std::slice::Iter<'a, Stmt>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}
impl From<Vec<Stmt>> for Statements {
    fn from(v: Vec<Stmt>) -> Self {
        Self {
            dense: v.into(),
            paged: None,
        }
    }
}
impl FromIterator<Stmt> for Statements {
    fn from_iter<I: IntoIterator<Item = Stmt>>(it: I) -> Self {
        it.into_iter().collect::<Vec<_>>().into()
    }
}
impl frontend::Edit for Statements {
    fn edit(&mut self) -> &mut [Stmt] {
        if self.paged.is_some() {
            *self = self.to_vec().into();
        }
        self.dense.edit()
    }
}

fn closed(s: &Stmt) -> bool {
    matches!(s.kind, StmtKind::Element(_, _, None))
        && walk::walk(vec![walk::Item::S(s)], |item| match item {
            walk::Item::S(child) => std::ptr::eq(*child, s),
            walk::Item::E(e) => !matches!(
                e.kind,
                ExprKind::Id(_) | ExprKind::Lambda(..) | ExprKind::New(..)
            ),
        })
}

impl Program {
    pub(crate) fn pages(&self) -> Option<&Paged> {
        let [root] = self.block.code.as_slice() else {
            return None;
        };
        let StmtKind::Element(_, _, Some(body)) = &root.kind else {
            return None;
        };
        body.code.paged.as_deref()
    }

    /// Mark closed sibling sequences once, at ordinary IR lowering. A header
    /// or non-local change follows the general statement parser and linker.
    pub(super) fn index_pages(&mut self, parsed: Option<&frontend::Parsed>, stats: &mut Stats) {
        let unit = Arc::get_mut(&mut self.0).unwrap();
        if !unit.imports.is_empty()
            || !unit.exports.is_empty()
            || !unit.contracts.requires.is_empty()
            || !unit.contracts.claims.is_empty()
            || !unit.contracts.annotations.is_empty()
        {
            return;
        }
        let [root] = unit.block.code.as_slice() else {
            return;
        };
        let StmtKind::Element(_, fields, Some(body)) = &root.kind else {
            return;
        };
        if body.code.len() <= PAGE
            || !fields.iter().all(|f| {
                matches!(
                    f,
                    Field::Arg(Expr {
                        kind: ExprKind::Str(_) | ExprKind::Bare(..),
                        ..
                    }) | Field::Named(
                        _,
                        _,
                        Expr {
                            kind: ExprKind::Str(_) | ExprKind::Bare(..),
                            ..
                        }
                    )
                )
            })
            || !body.code.iter().all(closed)
        {
            return;
        }
        let mut parts = Vec::with_capacity(body.code.len().div_ceil(PAGE));
        for (i, chunk) in body.code.chunks(PAGE).enumerate() {
            // Decoded programs can use the same executable pages without
            // any parser identities. Only editable sources need token ends.
            let ends = match parsed {
                Some(parsed) => {
                    let Some(ends) = chunk
                        .iter()
                        .enumerate()
                        .map(|(j, s)| parsed.end(s.at, i * PAGE + j + 1))
                        .collect::<Option<Box<[_]>>>()
                    else {
                        return;
                    };
                    ends
                }
                None => Box::default(),
            };
            parts.push(Page {
                items: chunk.into(),
                ends,
            });
        }
        // The syntax ID may survive a shifted prefix, but the lowered page
        // directory stores absolute positions in this revision.
        let Some(id) = frontend::identity(1) else {
            return;
        };
        let pages = Paged {
            id,
            parent: None,
            len: body.code.len(),
            pages: Tree::new(parts),
            changed: Box::default(),
            flat: OnceLock::new(),
        };
        stats.add("ir_pages_built", pages.pages.len() as u64);
        let root = Arc::make_mut(&mut Arc::make_mut(&mut unit.block.code.dense.0)[0].0);
        let StmtKind::Element(_, _, Some(body)) = &mut root.kind else {
            unreachable!()
        };
        body.code = Statements {
            paged: Some(Arc::new(pages)),
            ..Default::default()
        };
    }
}

/// Ranges are relative to one validated base revision, in increasing order.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Edit {
    pub start: usize,
    pub end: usize,
    pub inserted: usize,
}

impl Paged {
    fn locate(&self, edit: Edit) -> Option<(usize, usize)> {
        // Binary search the page boundaries; no walk of the previous tree.
        let (mut lo, mut hi) = (0, self.pages.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            let (page, by) = self.pages.get(mid);
            if page.items[0].byte.checked_add_signed(by.bytes)? <= edit.start {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let idx = lo.checked_sub(1)?;
        let (page, by) = self.pages.get(idx);
        let offset = edit.start.checked_add_signed(-by.bytes)?;
        let row = page
            .items
            .partition_point(|s| s.byte <= offset)
            .checked_sub(1)?;
        if edit.end > page.ends.get(row)?.checked_add_signed(by.bytes)? {
            return None;
        }
        Some((idx, row))
    }
}

impl Program {
    /// Reparse only the changed statements and splice persistent IR pages.
    /// Edits crossing a lexical or declaration boundary take the ordinary
    /// parser, which also owns diagnostics for malformed source.
    pub(crate) fn revise(
        &self,
        old: &str,
        src: &str,
        edits: &[Edit],
        stats: &mut Stats,
    ) -> Option<Self> {
        let p = self.pages()?;
        let inferred;
        let edits = if edits.is_empty() {
            let (start, suffix) = frontend::matching_edges(old, src);
            let suffix = suffix.min(old.len().min(src.len()) - start);
            inferred = [Edit {
                start,
                end: old.len() - suffix,
                inserted: src.len() - suffix - start,
            }];
            &inferred
        } else {
            edits
        };
        let mut selected = Vec::<(usize, usize, isize)>::new();
        let mut ascii_tail = self.positions.ascii_from(edits.first()?.start);
        let mut delta = 0;
        for &edit in edits {
            let (page, row) = p.locate(edit)?;
            let size = edit.inserted as isize - (edit.end - edit.start) as isize;
            if ascii_tail {
                let start = edit.start.checked_add_signed(delta)?;
                ascii_tail = src
                    .get(start..start + edit.inserted)
                    .is_some_and(str::is_ascii);
                delta += size;
            }
            if let Some((i, j, d)) = selected.last_mut() {
                if (*i, *j) == (page, row) {
                    *d += size;
                    continue;
                }
            }
            selected.push((page, row, size));
        }
        let positions = if ascii_tail {
            self.positions.clone()
        } else {
            Positions::new(src)
        };
        let mut pages = p.pages.clone();
        let mut changes = vec![];
        let mut scanned = 0;
        let mut built = 0;
        let mut relocated = 0;
        let mut parsed_bytes = 0;
        let mut sel = selected.iter().copied().peekable();
        while let Some(&(i, _, _)) = sel.peek() {
            let (page, by) = pages.get(i);
            let mut offset = by;
            let mut items = Vec::with_capacity(page.items.len());
            let mut ends = Vec::with_capacity(page.items.len());
            for (j, stmt) in page.items.iter().enumerate() {
                scanned += 1;
                let start = stmt.byte.checked_add_signed(offset.bytes)?;
                let at = stmt.at.checked_add_signed(offset.scalars)?;
                if let Some((_, _, size)) = sel.next_if(|(a, b, _)| (*a, *b) == (i, j)) {
                    offset.bytes += size;
                    let end = page.ends[j].checked_add_signed(offset.bytes)?;
                    let text = src.get(start..end)?;
                    let new = frontend::sibling(src, start, at, end)?;
                    let lowered = lower::sibling(&new, &positions)?;
                    if !closed(&lowered) {
                        return None;
                    }
                    let (prev, old_by) = p.pages.get(i);
                    let prior = old.get(
                        prev.items[j].byte.checked_add_signed(old_by.bytes)?
                            ..prev.ends[j].checked_add_signed(old_by.bytes)?,
                    )?;
                    offset.scalars +=
                        text.chars().count() as isize - prior.chars().count() as isize;
                    parsed_bytes += text.len();
                    items.push(lowered);
                    built += 1;
                } else {
                    if offset.bytes != 0 || offset.scalars != 0 {
                        relocated += 1;
                    }
                    items.push(shift(stmt, offset));
                }
                ends.push(page.ends[j].checked_add_signed(offset.bytes)?);
            }
            let change = Shift {
                bytes: offset.bytes - by.bytes,
                scalars: offset.scalars - by.scalars,
            };
            changes.push((i, change));
            pages = pages.replace(
                i,
                Page {
                    items: items.into(),
                    ends: ends.into(),
                },
                change,
            );
        }
        let id = frontend::identity(1)?;
        let mut unit = self.0.as_ref().clone();
        unit.positions = positions;
        let root = Arc::make_mut(&mut Arc::make_mut(&mut unit.block.code.dense.0)[0].0);
        root.id = Some(id);
        let StmtKind::Element(_, _, Some(body)) = &mut root.kind else {
            return None;
        };
        stats.add("ir_pages_built", changes.len() as u64);
        stats.add("ir_pages_reused", (pages.len() - changes.len()) as u64);
        stats.add("ir_page_rows_visited", scanned);
        stats.add("ir_statements_lowered", 1 + built);
        stats.add("ir_statements_reused", p.len as u64 - built);
        stats.add("ir_statements_relocated", relocated);
        stats.add("frontend_parsed_bytes", parsed_bytes as u64);
        stats.add("frontend_reused_bytes", (src.len() - parsed_bytes) as u64);
        body.code = Statements {
            paged: Some(Arc::new(Paged {
                id,
                parent: Some(p.id),
                pages,
                changed: changes.into(),
                len: p.len,
                flat: OnceLock::new(),
            })),
            ..Default::default()
        };
        Some(Self(Arc::new(unit)))
    }
}

#[test]
fn archiving_shifted_pages_matches_cold_offsets_without_flattening() {
    let compile = |s: &str| {
        lower(
            &frontend::parse_cached(s, None).unwrap(),
            None,
            &mut Stats::default(),
        )
    };
    let src = format!("vela! 0.9;svg!{{{}}}", "rect! 1 2 3 4;".repeat(PAGE + 1));
    let edited = src.replacen("rect! 1", "rect! 12345", 1);
    let revised = compile(&src)
        .revise(&src, &edited, &[], &mut Stats::default())
        .unwrap();
    assert_eq!(
        serde_json::to_vec(&revised).unwrap(),
        serde_json::to_vec(&compile(&edited)).unwrap()
    );
    assert!(revised.pages().unwrap().flat.get().is_none());
}
