//! Project-local formatting and linting for trusted workspaces.

mod discovery;
mod process;

pub use discovery::{ResolvedTool, Tool, Unavailable, discover};
pub use process::ToolError;
