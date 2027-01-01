//! SVG path data and arc length queries.
mod path;
pub(crate) mod path_commands;
mod path_data;
pub use path::Path2D;
pub use path_commands::path_signature;
pub use path_data::PathData;
#[cfg(test)]
mod tests;
