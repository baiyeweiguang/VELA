//! Compilation of pure scene generators to typed, single-assignment slots.
//!
//! Blocks retain control flow. Each output references a slice of the value
//! graph, so a material edit need not execute even the first geometry op.
//! Numeric registers, loop cursors and observed read sets are request-local.
mod cache;
mod eval;
mod lower;
mod specialize;

use crate::scene::columns::Shape;
use crate::scene::{Color, Error, Result};
pub use cache::DrawCache;
pub(crate) use lower::{regions, specialize};
use sha2::{Digest as _, Sha256};
use std::sync::Arc;

type Reg = usize;
type Digest = [u8; 32];
type Dependencies = u128;
// All supported geometry signatures have three or four scalar arguments.
type Coordinates = [f64; 4];
// Slot 0 is query time, followed by parameters. The high 32 bits address
// loop cursors by lexical depth, independent of the size of the domain.
const INDEX: usize = 96;

fn bits(mut m: u128) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        if m == 0 {
            return None;
        }
        let bit = m.trailing_zeros() as usize;
        m &= m - 1;
        Some(bit)
    })
}
const EXTERNAL: u128 = (1u128 << INDEX) - 1;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
enum Type {
    Scalar,
    Color,
    Flag,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Value {
    Scalar(f64),
    Color(Color),
    Flag(bool),
}

impl Value {
    fn ty(self) -> Type {
        match self {
            Self::Scalar(_) => Type::Scalar,
            Self::Color(_) => Type::Color,
            Self::Flag(_) => Type::Flag,
        }
    }
    fn bits(self) -> u64 {
        match self {
            Self::Scalar(x) => x.to_bits(),
            Self::Color(c) => u32::from_le_bytes(c) as u64,
            Self::Flag(b) => b as u64,
        }
    }
    fn scalar(self) -> f64 {
        let Self::Scalar(x) = self else {
            unreachable!("checked scalar operand")
        };
        x
    }
    fn color(self) -> Color {
        let Self::Color(x) = self else {
            unreachable!("checked color operand")
        };
        x
    }
}

use super::numeric::map::Kernel;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Op {
    Fold(usize, usize),
    Scan(usize, usize),
    Input(u8),
    Literal(Value),
    Kernel(Kernel),
}

/// A moved instruction retains its typed operands and fingerprint. Only the
/// position is revision-local unless its register numbers have changed.
#[derive(Debug, Clone, PartialEq)]
struct Inst {
    at: usize,
    data: Arc<Instruction>,
}

impl std::ops::Deref for Inst {
    type Target = Instruction;
    fn deref(&self) -> &Instruction {
        &self.data
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Instruction {
    op: Op,
    args: Box<[Reg]>,
    ty: Type,
    conditional: bool,
    code: Digest,
    deps: Dependencies,
    depth: usize,
}

#[derive(Debug, Clone, PartialEq)]
struct Port {
    shape: Shape,
    literal: bool,
    args: Box<[Reg]>,
    code: Digest,
    deps: Dependencies,
}

#[derive(Debug, Default, Clone, PartialEq)]
struct Pose {
    opacity: Option<Reg>,
}

#[derive(Debug, Clone, PartialEq)]
struct Draw {
    geometry: Port,
    fill: Option<Reg>,
    stroke: Option<Reg>,
    width: Option<Reg>,
    pose: Pose,
}

#[derive(Debug, Clone, PartialEq)]
enum Item {
    Draw(Arc<Draw>),
    Group(Pose, Block),
    Loop(usize, Reg, Reg, Block),
    If(Reg, Block, Block),
}
type Block = Vec<(usize, Item)>;

#[derive(Debug, Clone, PartialEq)]
struct Param {
    name: String,
    default: f64,
    at: usize,
}

/// A specialized draw loop over Program IR. Only the lowering pass constructs slots.
/// The same program may execute simultaneously against unrelated snapshots.
#[derive(Debug)]
pub struct DrawKernel {
    pages: Option<lower::Pages>,
    region_offset: [f64; 2],
    pub(crate) node_limit: usize,
    folds: Vec<super::numeric::Fold>,
    pub(crate) retained_root: Option<usize>,
    params: Vec<Param>,
    code: Vec<Inst>,
    size: [Reg; 2],
    entry: Block,
    integer_slots: Dependencies,
    lowered: std::collections::HashMap<u64, lower::Lowered>,
}

impl DrawKernel {
    /// Conservative feature summary. Dead branches can only over-invalidate.
    pub(crate) fn has_folds(&self) -> bool {
        !self.folds.is_empty()
    }
    pub fn uses_time(&self) -> bool {
        self.code.iter().any(|i| i.deps & 1 != 0)
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod incremental_tests;
