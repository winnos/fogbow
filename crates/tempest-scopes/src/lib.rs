//! Named sets of project files.

mod config;
mod matcher;
mod parse;
mod write;

pub use config::{CONFIG_PATH, LoadedScope, Scope, ScopeFile, ScopesError};
pub use matcher::{BuiltIn, Matcher, Membership, ScopeRef, TESTS_PATTERN};
pub use parse::{Expr, PatternError, parse};
pub use write::save_scopes;
