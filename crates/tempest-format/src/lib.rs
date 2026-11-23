//! Project-local formatting and linting for trusted workspaces.

mod discovery;

pub use discovery::{ResolvedTool, Tool, Unavailable, discover};
