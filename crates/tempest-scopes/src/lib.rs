//! Named sets of project files.

mod matcher;
mod parse;

pub use matcher::{BuiltIn, Matcher, Membership, ScopeRef, TESTS_PATTERN};
pub use parse::{Expr, PatternError, parse};
