//! Byte-oriented diffs for Tempest.

mod emit;
mod lines;
mod model;
mod unified;

pub use emit::emit_hunks;
pub use emit::emit_lines;
pub use emit::{PatchBase, emit_single_hunk};
pub use lines::diff_lines;
pub use model::{Hunk, Line, LineKind};
pub use unified::{FileChange, FileDiff, ParseError, parse_unified};
