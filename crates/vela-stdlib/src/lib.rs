//! Deterministic kernels used by VELA. No parser, VM, file access or process state.
#![forbid(unsafe_code)]
pub mod audio;
pub mod binding;
pub mod math;
#[cfg(feature = "spatial")]
pub mod space3d;
pub mod value;
pub mod vector;

// Retain the public Rust names used by existing hosts.
pub use binding::error::{Error, Result};
pub use binding::registry::{exports, missing};
pub use binding::{clock, host};
pub use math::{matrix, number};
#[cfg(feature = "spatial")]
pub use space3d::primitives as geometry;
pub use value::TypedArray;
pub use vector::{image, motion, path, ports, svg};
