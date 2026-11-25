//! JSON language services for Tempest.

mod diagnostic;
pub mod syntax;

pub use diagnostic::{Diagnostic, Severity};
pub use syntax::{LineIndex, Position, Token, TokenKind, tokenize};
