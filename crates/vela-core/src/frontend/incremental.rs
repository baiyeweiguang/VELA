//! Memoize completed statements at real parser boundaries. The surrounding
//! block still processes imports, exports, parameters and duplicate bindings.
//! A fragment never contains resolved names, values or execution results.
use super::{
    lexer, walk, Block, Body, Context, Expr, ExprKind, Field, Parser, Program, Stmt, StmtKind,
};
use crate::Result;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};

mod offsets;

/// Access a mutable child during source relocation. Syntax owns its nodes,
/// while the IR can still have concurrent readers of the previous revision.
pub(crate) trait Edit: std::ops::Deref {
    fn edit(&mut self) -> &mut Self::Target;
}

impl<T> Edit for Box<T> {
    fn edit(&mut self) -> &mut T {
        self
    }
}

impl<T> Edit for Vec<T> {
    fn edit(&mut self) -> &mut [T] {
        self
    }
}

#[cfg(test)]
mod tests;

/// A frozen parse and per-revision source byte counts. Trivia between adjacent
/// reused statements is scanned again and is charged to parsed_bytes.
#[derive(Clone, Debug)]
pub(crate) struct Parsed {
    program: Arc<Program>,
    pub parsed_bytes: usize,
    pub reused_bytes: usize,
    source: Arc<str>,
    spans: Arc<[Span]>,
}

impl Parsed {
    // Keep the syntax tree immutable so its source ranges cannot be invalidated
    // by replacing or editing it through Arc::make_mut.
    pub(crate) fn program(&self) -> &Program {
        &self.program
    }

    pub(crate) fn source(&self) -> &str {
        &self.source
    }

    pub(crate) fn end(&self, at: usize, hint: usize) -> Option<usize> {
        let span = self.spans.get(hint)?;
        (span.at == at).then_some(span.pos + span.bytes)
    }

    /// Most lowering visits follow parser order. A generated statement or
    /// reordered subtree may miss the hint, so always verify the scalar offset.
    pub(crate) fn statement(&self, at: usize, hint: usize) -> Option<(u64, usize)> {
        let span = match self.spans.get(hint) {
            Some(s) if s.at == at => s,
            _ => &self.spans[self.spans.binary_search_by_key(&at, |s| s.at).ok()?],
        };
        Some((span.id, span.pos))
    }

    /// In-process identity of a complete parsed statement at a Unicode scalar
    /// offset. This never participates in serialization or content hashing.
    #[cfg(test)]
    fn statement_id(&self, at: usize) -> Option<u64> {
        Some(self.statement(at, 0)?.0).filter(|id| *id != 0)
    }

    /// UTF-8 byte position of a statement's first token.
    #[cfg(test)]
    fn statement_byte(&self, at: usize) -> Option<usize> {
        Some(self.statement(at, 0)?.1)
    }
}

#[derive(Clone, Copy, Debug)]
struct Span {
    id: u64,
    pos: usize,
    at: usize,
    bytes: usize,
    chars: usize,
    depth: usize,
    context: Context,
    in_loop: bool,
    in_switch: bool,
}

struct Previous<'s> {
    parsed: &'s Parsed,
    statements: HashMap<usize, &'s Stmt>,
    prefix: usize,
    suffix: usize,
    comparisons_left: usize,
    next_old: usize,
}

// The boundaries can split a UTF-8 character. Only complete ranges
// from the previous parser are ever used to advance the new cursor.
// Equal prefix and suffix ranges may overlap when inserting repeated text.
pub(crate) fn matching_edges(old: &str, source: &str) -> (usize, usize) {
    let prefix = source
        .bytes()
        .zip(old.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    let suffix = source
        .bytes()
        .rev()
        .zip(old.bytes().rev())
        .take_while(|(a, b)| a == b)
        .count();
    (prefix, suffix)
}

impl<'s> Previous<'s> {
    fn new(parsed: &'s Parsed, source: &str) -> Self {
        let mut statements = HashMap::with_capacity(parsed.spans.len());
        let mut stack = vec![];
        walk::block(&mut stack, &parsed.program.block);
        walk::walk(stack, |item| {
            if let walk::Item::S(stmt) = item {
                statements.insert(stmt.at, *stmt);
            }
            true
        });
        let (prefix, suffix) = matching_edges(&parsed.source, source);
        Self {
            parsed,
            statements,
            prefix,
            suffix,
            comparisons_left: source.len().saturating_mul(2),
            next_old: 0,
        }
    }

    fn find(
        &mut self,
        source: &str,
        start: Span,
        ordinal: usize,
    ) -> Option<(Span, &'s Stmt, &'s [Span])> {
        let spans = &self.parsed.spans;
        let tail = source.len() - start.pos;
        let in_suffix = tail <= self.suffix;
        let i = if in_suffix || start.pos < self.prefix {
            let pos = if in_suffix {
                self.parsed.source.len() - tail
            } else {
                start.pos
            };
            if spans.get(ordinal).is_some_and(|s| s.pos == pos) {
                ordinal
            } else {
                spans.binary_search_by_key(&pos, |s| s.pos).ok()?
            }
        } else {
            // Several edits can leave complete statements between them.
            ordinal
        };
        // An insertion can make equal prefix and suffix ranges overlap in
        // the old file. Each old identity can survive at most once per tree.
        if i < self.next_old {
            return None;
        }
        let old = *spans.get(i)?;
        if old.context != start.context
            || old.depth != start.depth
            || old.in_loop != start.in_loop
            || old.in_switch != start.in_switch
        {
            return None;
        }
        let end = old.pos + old.bytes;
        if !in_suffix && (old.pos != start.pos || end > self.prefix) {
            if old.pos == start.pos && old.pos < self.prefix {
                // This range contains the first edit.
                return None;
            }
            // Failed comparisons of nested statements must not turn a
            // change near the bottom of a deep tree into quadratic work.
            self.comparisons_left = self.comparisons_left.checked_sub(old.bytes)?;
            if !source[start.pos..].starts_with(&self.parsed.source[old.pos..end]) {
                return None;
            }
        }
        let stmt = *self.statements.get(&old.at)?;
        // Tail returns depend on the closing brace outside the cached range.
        if matches!(stmt.kind, StmtKind::Return(_))
            && !self.parsed.source[old.pos..end].ends_with(';')
        {
            return None;
        }
        // A new else can attach through an unbraced loop. A function may
        // consume a following semicolon. Re-enter the parser at these seams.
        if !in_suffix
            && matches!(
                stmt.kind,
                StmtKind::If(..) | StmtKind::Loop { .. } | StmtKind::Function { .. }
            )
        {
            let next = lexer::trivia(&source[start.pos + old.bytes..]);
            if next.starts_with("/*") || matches!(lexer::word(next), "else" | ";") {
                return None;
            }
        }
        let n = if spans.get(i + 1).is_some_and(|s| s.pos < end) {
            spans[i..].partition_point(|s| s.pos < end)
        } else {
            1
        };
        self.next_old = i + n;
        Some((old, stmt, &spans[i..i + n]))
    }
}

pub(super) struct Reuse<'s> {
    previous: Option<Previous<'s>>,
    spans: Vec<Span>,
    // Optional lookahead can consume trailing trivia. The span must end
    // at the final token, especially for a line comment at the old EOF.
    pub(super) last_token: (usize, usize),
    reused: usize,
}

impl Parser<'_> {
    pub(super) fn memoize(
        &mut self,
        parse: impl FnOnce(&mut Self) -> Result<Stmt>,
    ) -> Result<Stmt> {
        let Some(cache) = &mut self.reuse else {
            return parse(self);
        };
        let start = Span {
            id: 0,
            pos: self.pos,
            at: self.at,
            bytes: 0,
            chars: 0,
            depth: self.depth,
            context: self.context,
            in_loop: self.loops != 0,
            in_switch: self.switches != 0,
        };
        let i = cache.spans.len();
        if let Some(prev) = &mut cache.previous {
            if let Some((old, stmt, nested)) = prev.find(self.source, start, i) {
                let mut copy = stmt.clone();
                if old.at != start.at {
                    let shift = |at: &mut usize| *at = *at - old.at + start.at;
                    offsets::relocate(
                        &mut copy,
                        shift,
                        |s| {
                            shift(&mut s.at);
                            &mut s.kind
                        },
                        |e| shift(&mut e.at),
                    );
                }
                for (at, domain) in prev
                    .parsed
                    .program
                    .contracts
                    .annotations
                    .range(old.at..old.at + old.chars)
                {
                    self.contracts
                        .annotations
                        .insert(at - old.at + start.at, domain.clone());
                }
                cache.spans.extend(nested.iter().map(|s| Span {
                    pos: s.pos - old.pos + start.pos,
                    at: s.at - old.at + start.at,
                    ..*s
                }));
                self.pos += old.bytes;
                self.at += old.chars;
                cache.last_token = (self.pos, self.at);
                cache.reused += old.bytes;
                return Ok(copy);
            }
        }
        cache.spans.push(start);
        let stmt = parse(self)?;
        let cache = self.reuse.as_mut().unwrap();
        cache.spans[i].bytes = cache.last_token.0 - start.pos;
        cache.spans[i].chars = cache.last_token.1 - start.at;
        Ok(stmt)
    }
}

#[cfg(test)]
pub(crate) fn parse_cached(source: &str, previous: Option<&Parsed>) -> Result<Parsed> {
    parse_shared(&Arc::from(source), previous)
}

/// Parse using the same grammar and contextual scanner as [super::parse].
/// Retain the editor's immutable source allocation across the parser and IR.
pub(super) fn parse_shared(source: &Arc<str>, previous: Option<&Parsed>) -> Result<Parsed> {
    if let Some(prev) = previous.filter(|p| Arc::ptr_eq(&p.source, source) || p.source == *source) {
        return Ok(Parsed {
            parsed_bytes: 0,
            reused_bytes: source.len(),
            ..prev.clone()
        });
    }
    let mut parser = Parser::new(source, false);
    parser.reuse = Some(Reuse {
        previous: previous.map(|p| Previous::new(p, source)),
        spans: Vec::with_capacity(previous.map_or(0, |p| p.spans.len())),
        last_token: (0, 0),
        reused: 0,
    });
    let program = Arc::new(parser.program()?);
    let mut cache = parser.reuse.unwrap();
    // Only copied ranges already have IDs. Reserve one batch per successful
    // parse, disabling identity-based reuse on exhaustion instead of wrapping.
    let count = cache.spans.iter().filter(|s| s.id == 0).count() as u64;
    if let Some(first) = identity(count) {
        for (span, id) in cache.spans.iter_mut().filter(|s| s.id == 0).zip(first..) {
            span.id = id;
        }
    }
    Ok(Parsed {
        program,
        parsed_bytes: source.len() - cache.reused,
        reused_bytes: cache.reused,
        source: source.clone(),
        spans: cache.spans.into(),
    })
}

pub(crate) fn identity(count: u64) -> Option<u64> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
        n.checked_add(count)
    })
    .ok()
}

/// Re-enter the ordinary parser at the first token of a direct child of a
/// top-level element. Reuse is legal only if both seams are unchanged.
pub(crate) fn sibling(source: &str, pos: usize, at: usize, end: usize) -> Option<Stmt> {
    let mut parser = Parser::new(source, false);
    parser.pos = pos;
    parser.at = at;
    parser.depth = 1;
    parser.reuse = Some(Reuse {
        previous: None,
        spans: Vec::new(),
        last_token: (pos, at),
        reused: 0,
    });
    // Imports/exports have extra checks in Parser::block.
    if matches!(parser.peek().ok()?, "import" | "export") || parser.pos != pos {
        return None;
    }
    let item = parser.statement().ok()?;
    let cache = parser.reuse?;
    if cache.last_token.0 != end
        || cache.spans.len() != 1
        || !parser.contracts.annotations.is_empty()
        || !matches!(item.kind, StmtKind::Element(_, _, None))
    {
        return None;
    }
    Some(item)
}
