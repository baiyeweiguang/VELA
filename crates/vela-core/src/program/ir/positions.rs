//! Sparse UTF-8 source map. A page holds the extra bytes per scalar as two
//! bit planes. ASCII-only pages require no space and a lookup never rescans
//! source text, including for a location preceding a later non-ASCII token.
use super::{offsets, List, Stmt};
use crate::frontend::Edit;
use std::sync::Arc;

#[derive(Clone, Debug, Default)]
pub(super) struct Positions(Arc<[Page]>);

#[derive(Debug)]
struct Page {
    first: usize,
    extra: usize,
    low: u64,
    high: u64,
}

impl Positions {
    pub(super) fn new(source: &str) -> Self {
        let mut pages = Vec::<Page>::new();
        if !source.is_ascii() {
            for (at, (byte, c)) in source.char_indices().enumerate() {
                if c.is_ascii() {
                    continue;
                }
                let first = at / 64 * 64;
                if pages.last().is_none_or(|page| page.first != first) {
                    pages.push(Page {
                        first,
                        extra: byte - at,
                        low: 0,
                        high: 0,
                    });
                }
                let page = pages.last_mut().unwrap();
                let bit = 1 << (at - first);
                let extra = c.len_utf8() - 1;
                if extra & 1 != 0 {
                    page.low |= bit;
                }
                if extra & 2 != 0 {
                    page.high |= bit;
                }
            }
        }
        Self(pages.into())
    }

    // Conservative upper bound on the last non-ASCII byte. Edits to the
    // ASCII tail share this whole map, even for a Unicode file header.
    pub(super) fn ascii_from(&self, byte: usize) -> bool {
        self.0
            .last()
            .is_none_or(|p| self.byte(p.first + 64) <= byte)
    }

    pub(super) fn byte(&self, at: usize) -> usize {
        let i = self.0.partition_point(|page| page.first <= at);
        let Some(page) = self.0[..i].last() else {
            return at;
        };
        let n = at - page.first;
        let mask = if n >= 64 { u64::MAX } else { (1 << n) - 1 };
        at + page.extra
            + (page.low & mask).count_ones() as usize
            + 2 * (page.high & mask).count_ones() as usize
    }
}

impl<T: Clone> Edit for List<T> {
    fn edit(&mut self) -> &mut [T] {
        Arc::make_mut(&mut self.0)
    }
}

impl<T: Clone> Edit for Arc<T> {
    fn edit(&mut self) -> &mut T {
        Arc::make_mut(self)
    }
}

impl Stmt {
    /// Only positions change within a parser-matched fragment. Keep decoded
    /// opcodes, literal payloads, binding plans and nested statement IDs.
    pub(super) fn relocated(&self, at: usize, byte: usize) -> Self {
        let mut copy = self.clone();
        let shift = |p: &mut usize| *p = *p - self.at + at;
        offsets::relocate(
            &mut copy,
            shift,
            |s| {
                let inst = Arc::make_mut(&mut s.0);
                shift(&mut inst.at);
                inst.byte = inst.byte - self.byte + byte;
                &mut inst.kind
            },
            |e| {
                shift(&mut e.at);
                e.byte = e.byte - self.byte + byte;
            },
        );
        copy
    }
}
