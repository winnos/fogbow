//! Byte-oriented diffs for Tempest.

mod lines;
mod model;

pub use lines::diff_lines;
pub use model::{Hunk, Line, LineKind};
