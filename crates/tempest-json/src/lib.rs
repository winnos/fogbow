//! JSON language services for Tempest.

mod diagnostic;
pub mod syntax;

pub use diagnostic::{Diagnostic, Severity};
pub use syntax::{
    Document, LineIndex, Mode, Node, NodeKind, Position, Property, Token, TokenKind, Value, parse,
    tokenize,
};
