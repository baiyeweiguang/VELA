//! Account for cached work and attach SVG nodes to the current VM.
mod cache;
pub mod frames;
use crate::space3d::scene::ShapeStyle;
pub(crate) use crate::space3d::*;

pub use crate::binding::Counters as Stats;
pub mod encoding;
mod output;

pub(crate) use output::draw;
