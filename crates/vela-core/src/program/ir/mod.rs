//! Immutable executable instructions for the VELA VM. Operators and visual
//! directives have been decoded, each block has a lexical allocation plan,
//! and closures can share both their instructions and parameter patterns.
mod lower;
mod ops;
pub(crate) mod pages;
mod positions;
pub use pages::Statements;
#[cfg(test)]
mod tests;
// The generic traversal resolves its node types from the enclosing module.
// Here it visits executable instructions, never the parser's syntax tree.
#[path = "../../frontend/walk.rs"]
pub(crate) mod walk;
mod offsets {
    // Instantiate the same relocation visitor for the IR's shared children.
    include!("../../frontend/incremental/offsets.rs");
}

use crate::frontend::{Contracts, Import};
use serde::{Deserialize, Serialize};
use std::{ops::Deref, sync::Arc};

pub(crate) use lower::lower;
pub use ops::{Directive, LoopKind, Op};
use positions::Positions;

// Grow only at recursive IR boundaries. JSON depth counts wrappers, not
// language nesting, so a fixed JSON depth limit rejects valid scene trees.
mod nested {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    pub(super) fn serialize<S: Serializer, T: Serialize>(v: &T, s: S) -> Result<S::Ok, S::Error> {
        stacker::maybe_grow(128 << 10, 2 << 20, || v.serialize(s))
    }
    pub(super) fn deserialize<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
        d: D,
    ) -> Result<T, D::Error> {
        stacker::maybe_grow(128 << 10, 2 << 20, || T::deserialize(d))
    }
}

// JSON would otherwise collapse non-finite literals to null.
mod number {
    use serde::{Deserialize, Deserializer, Serializer};
    pub(super) fn serialize<S: Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u64(v.to_bits())
    }
    pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
        u64::deserialize(d).map(f64::from_bits)
    }
}

/// A frozen slice. Cloning an instruction never copies its argument lists.
#[derive(Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct List<T>(Arc<[T]>);

impl<T> List<T> {
    pub fn as_slice(&self) -> &[T] {
        &self.0
    }
}
impl<T> Clone for List<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<T> Default for List<T> {
    fn default() -> Self {
        Self(Arc::default())
    }
}
impl<T> From<Vec<T>> for List<T> {
    fn from(values: Vec<T>) -> Self {
        Self(values.into())
    }
}
impl<T> FromIterator<T> for List<T> {
    fn from_iter<I: IntoIterator<Item = T>>(values: I) -> Self {
        Self(values.into_iter().collect())
    }
}
impl<T> Deref for List<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        self.as_slice()
    }
}
impl<'a, T> IntoIterator for &'a List<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Program(Arc<Unit>);

impl Deref for Program {
    type Target = Unit;
    fn deref(&self) -> &Unit {
        &self.0
    }
}

impl Program {
    pub(crate) fn restore_positions(&mut self, text: &str) {
        Arc::make_mut(&mut self.0).positions = Positions::new(text);
        self.index_pages(None, &mut Default::default());
    }
    /// Translate a file-local Unicode scalar offset, including metadata.
    pub fn byte(&self, at: usize) -> usize {
        self.positions.byte(at)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Unit {
    pub version: String,
    pub contracts: Contracts,
    pub imports: Vec<Import>,
    pub exports: Vec<String>,
    pub block: Block,
    #[serde(skip)]
    positions: Positions,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Block {
    pub code: Statements,
    /// Indices of declarations, in source order, for lexical instantiation.
    pub declarations: List<usize>,
}

impl Block {
    /// Only a function explicitly returning a visual body participates in
    /// tag lookup. Numeric helpers and macros cannot shadow XML tags.
    pub(crate) fn fragment_factory(&self) -> bool {
        self.code.iter().any(|s| {
            matches!(
                &s.kind,
                StmtKind::Return(Some(Expr {
                    kind: ExprKind::Fragment(_),
                    ..
                }))
            )
        })
    }
}

// Dropping the final owner of a deeply nested visual tree needs the same
// stack guard as lowering it. Copies held by closures normally only decrement
// an Arc counter.
impl Drop for Block {
    fn drop(&mut self) {
        if !self.code.is_empty() {
            stacker::maybe_grow(128 * 1024, 2 * 1024 * 1024, || {
                drop(std::mem::take(&mut self.code));
            });
        }
    }
}

/// A statement handle can be retained across revisions and shared by all
/// readers. Only the lowering pass constructs executable instructions.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Stmt(Arc<Instruction>);

impl Deref for Stmt {
    type Target = Instruction;
    fn deref(&self) -> &Instruction {
        &self.0
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Instruction {
    pub at: usize,
    #[serde(with = "nested")]
    pub kind: StmtKind,
    pub byte: usize,
    /// Only complete source statements have stable identities. Loop
    /// initializers and implicit literal children are generated instructions.
    #[serde(skip)]
    pub id: Option<u64>,
    pub names: List<String>,
    count: usize,
}

/// Shared induction descriptor for ordinary loops, maps, scans and fixed
/// inner loops. Determined by executable operands, never by editor metadata.
pub(crate) struct Counted<'a> {
    pub target: &'a Expr,
    pub start: &'a Expr,
    pub end: &'a Expr,
    pub stride: f64,
    pub inclusive: bool,
    pub body: &'a Block,
}

impl Counted<'_> {
    /// In this interval the increment, difference and last inclusive update
    /// all have exact binary64 representations.
    pub fn trips(&self, first: f64, end: f64) -> Option<usize> {
        let integer = |x: f64| x.fract() == 0. && x.abs() < (1_u64 << 52) as f64;
        let count = self.stride * (end - first) + f64::from(self.inclusive);
        (integer(first) && integer(end) && count <= usize::MAX as f64).then_some(count as usize)
    }
}

impl Stmt {
    pub(crate) fn counted(&self) -> Option<Counted<'_>> {
        let StmtKind::Loop {
            kind: LoopKind::For,
            init: Some(init),
            cond: Some(test),
            update,
            body,
        } = &self.kind
        else {
            return None;
        };
        let StmtKind::Declare {
            mutable: true,
            bindings,
        } = &init.kind
        else {
            return None;
        };
        let [(target, Some(start))] = bindings.as_slice() else {
            return None;
        };
        let ExprKind::Binary(compare, left, end) = &test.kind else {
            return None;
        };
        let [Expr {
            kind: ExprKind::Update(step, dest, _),
            ..
        }] = update.as_slice()
        else {
            return None;
        };
        let index = target.ident()?;
        if left.ident()? != index || dest.ident()? != index {
            return None;
        }
        use Op::*;
        let stride = match (compare, step) {
            (Lt | Le, Inc) => 1.,
            (Gt | Ge, Dec) => -1.,
            _ => return None,
        };
        Some(Counted {
            target,
            start,
            end,
            stride,
            inclusive: matches!(compare, Le | Ge),
            body,
        })
    }

    pub(crate) fn work_duration(&self) -> Option<&Expr> {
        let StmtKind::Setting(Directive::Duration, fields, None) = &self.kind else {
            return None;
        };
        match &fields[..] {
            [Field::Arg(expr), ..] => Some(expr),
            _ => None,
        }
    }

    pub fn binding_names(&self) -> Vec<&str> {
        self.names.iter().map(String::as_str).collect()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum StmtKind {
    Raw(String),
    Declare {
        mutable: bool,
        bindings: List<(Expr, Option<Expr>)>,
    },
    Function {
        name: String,
        params: List<Expr>,
        body: Block,
        is_macro: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        external: bool,
    },
    Block(Block),
    Seed(Option<Expr>),
    If(Expr, Block, Option<Block>),
    Switch(Expr, List<(Option<Expr>, usize)>, Block),
    Loop {
        kind: LoopKind,
        init: Option<Arc<Stmt>>,
        cond: Option<Expr>,
        update: List<Expr>,
        body: Block,
    },
    Break,
    Continue,
    Return(Option<Expr>),
    Expr(Expr),
    Element(String, List<Field>, Option<Block>),
    Setting(Directive, List<Field>, Option<Block>),
    Literal(String, String, Expr),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Field {
    Arg(Expr),
    Named(String, usize, Expr),
    Spread(Expr),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Expr {
    pub at: usize,
    pub byte: usize,
    #[serde(with = "nested")]
    pub kind: ExprKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ExprKind {
    Fragment(Block),
    Null,
    Bool(bool),
    Num(#[serde(with = "number")] f64),
    // Repositioning an operand does not copy its literal payload.
    Str(Arc<str>),
    /// An unresolved tag may bind either XML spelling or a numeric parameter.
    Bare(Arc<str>, #[serde(with = "number")] f64),
    Units(Vec<u16>),
    Id(String),
    New(String, List<Expr>),
    Array(List<Expr>),
    Object(List<(Option<Expr>, Expr)>),
    Template(List<Expr>),
    Lambda(String, List<Expr>, Body),
    Get(Arc<Expr>, Arc<Expr>, bool),
    Call(Arc<Expr>, List<Expr>, bool),
    Chain(Arc<Expr>),
    Spread(Arc<Expr>),
    Group(Arc<Expr>),
    Unary(Op, Arc<Expr>),
    Binary(Op, Arc<Expr>, Arc<Expr>),
    Choose(Arc<Expr>, Arc<Expr>, Arc<Expr>),
    Assign(Op, Arc<Expr>, Arc<Expr>),
    Update(Op, Arc<Expr>, bool),
    ArrayPattern(List<Option<Expr>>),
    ObjectPattern(List<(Option<Expr>, Expr)>),
    Named(String, Arc<Expr>),
    Attrs(Arc<Expr>),
    Rest(Arc<Expr>),
    Default(Arc<Expr>, Arc<Expr>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Body {
    Block(Block),
    Expr(Arc<Expr>),
}

#[derive(Clone, Copy)]
pub(crate) enum BodyRef<'a> {
    Block(&'a Block),
    Expr(&'a Expr),
}

impl<'a> From<&'a Body> for BodyRef<'a> {
    fn from(value: &'a Body) -> Self {
        match value {
            Body::Block(b) => Self::Block(b),
            Body::Expr(e) => Self::Expr(e),
        }
    }
}

impl Expr {
    pub(crate) fn parameter(&self) -> Option<&str> {
        match &self.kind {
            ExprKind::Default(p, _) => p.ident(),
            _ => self.ident(),
        }
    }

    pub(crate) fn ident(&self) -> Option<&str> {
        if let ExprKind::Id(name) = &self.kind {
            Some(name)
        } else {
            None
        }
    }
}

/// Use exactly the same positional/named mapping in staging and execution.
/// The normal function binder handles omitted parameters and defaults.
#[derive(Clone, Copy)]
pub(crate) enum TagParams<'a> {
    User(&'a [Expr]),
    Library(vela_stdlib::binding::Signature),
}

impl TagParams<'_> {
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::User(p) => p.len(),
            Self::Library(p) => p.names.len(),
        }
    }
    pub(crate) fn attrs(&self) -> bool {
        matches!(self,Self::User(p) if matches!(p.last().map(|p|&p.kind),Some(ExprKind::Attrs(_))))
    }
    pub(crate) fn complete_slots(
        &self,
        fields: &[Field],
        block: Option<usize>,
    ) -> crate::Result<Vec<usize>> {
        let slots = self.slots(fields, block)?;
        if let Self::Library(sig) = self {
            if let Some(Field::Named(_, at, _)) =
                fields.iter().find(|f| matches!(f, Field::Named(..)))
            {
                if let Some(i) = (0..sig.required).find(|i| !slots.contains(i)) {
                    return Err(crate::Error::new(
                        *at,
                        "E_FRAGMENT",
                        format!("Missing required parameter {}", sig.names[i]),
                    ));
                }
            }
        }
        Ok(slots)
    }
    pub(crate) fn slots(
        &self,
        fields: &[Field],
        block: Option<usize>,
    ) -> crate::Result<Vec<usize>> {
        match *self {
            Self::User(params) => {
                let attrs = self.attrs();
                let params = &params[..params.len() - usize::from(attrs)];
                element_slots_by(
                    params,
                    Expr::parameter,
                    matches!(params.last().map(|p| &p.kind), Some(ExprKind::Rest(_))),
                    attrs,
                    fields,
                    block,
                )
            }
            Self::Library(params) => {
                element_slots_by(params.names, |p| Some(*p), false, false, fields, block)
            }
        }
    }
}

pub(crate) fn element_slots_by<T>(
    params: &[T],
    parameter: fn(&T) -> Option<&str>,
    rest: bool,
    attrs: bool,
    fields: &[Field],
    block: Option<usize>,
) -> crate::Result<Vec<usize>> {
    let mut occupied = vec![
        false;
        if rest {
            params.len().max(fields.len())
        } else {
            params.len()
        }
    ];
    let extra = params.len().max(fields.len());
    let mut explicit = std::collections::HashSet::new();
    let names = std::cell::OnceCell::new();
    let mut slots = fields
        .iter()
        .enumerate()
        .map(|(i, field)| {
            let (slot, at) = match field {
                Field::Arg(expr) => (i, expr.at),
                Field::Named(name, at, _) => (
                    names
                        .get_or_init(|| {
                            params
                                .iter()
                                .enumerate()
                                .filter_map(|(i, p)| parameter(p).map(|k| (k, i)))
                                .collect::<std::collections::HashMap<_, _>>()
                        })
                        .get(name.as_str())
                        .copied()
                        .or_else(|| (attrs && name != "children").then_some(extra))
                        .ok_or_else(|| {
                            crate::Error::new(
                                *at,
                                "E_FRAGMENT",
                                format!("Unknown element parameter {name}"),
                            )
                        })?,
                    *at,
                ),
                Field::Spread(_) => return Ok(extra),
            };
            if slot == extra && attrs {
                if let Field::Named(key, _, _) = field {
                    if !explicit.insert(key) {
                        return Err(crate::Error::new(at, "E_DUP_ATTR", "Duplicate attribute"));
                    }
                    return Ok(extra);
                }
            }
            let Some(used) = occupied.get_mut(slot) else {
                return Err(crate::Error::new(
                    at,
                    "E_FRAGMENT",
                    "Too many element arguments",
                ));
            };
            if std::mem::replace(used, true) {
                return Err(crate::Error::new(
                    at,
                    "E_DUP_ATTR",
                    "Duplicate element argument",
                ));
            }
            Ok(slot)
        })
        .collect::<crate::Result<Vec<_>>>()?;
    // The block follows all explicit arguments even when its formal
    // parameter precedes other named parameters.
    if let Some(at) = block {
        let slot = params
            .iter()
            .position(|p| parameter(p) == Some("children"))
            .ok_or_else(|| {
                crate::Error::new(at, "E_FRAGMENT", "A child block needs a children parameter")
            })?;
        if occupied[slot] {
            return Err(crate::Error::new(
                at,
                "E_DUP_ATTR",
                "Duplicate children argument",
            ));
        }
        slots.push(slot);
    }
    Ok(slots)
}

impl Field {
    pub(crate) fn placement(&self) -> Option<&Expr> {
        match self {
            Self::Named(k, _, e) if k == "key" => Some(e),
            _ => None,
        }
    }
}
pub(crate) fn arguments_only(fields: &[Field]) -> std::borrow::Cow<'_, [Field]> {
    if fields.iter().any(|f| f.placement().is_some()) {
        std::borrow::Cow::Owned(
            fields
                .iter()
                .filter(|f| f.placement().is_none())
                .cloned()
                .collect(),
        )
    } else {
        std::borrow::Cow::Borrowed(fields)
    }
}
pub(crate) fn call_fields(args: &[Expr]) -> Vec<Field> {
    args.iter()
        .map(|e| match &e.kind {
            ExprKind::Named(k, v) => Field::Named(k.clone(), e.at, v.as_ref().clone()),
            _ => Field::Arg(e.clone()),
        })
        .collect()
}
