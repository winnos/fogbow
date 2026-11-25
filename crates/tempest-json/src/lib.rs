//! JSON language services for Tempest.

mod diagnostic;
mod schema;
pub mod syntax;

pub use diagnostic::{Diagnostic, Severity};
pub use schema::{Draft, SchemaError, SchemaId, SchemaSet};
pub use syntax::{
    Document, LineIndex, Mode, Node, NodeKind, Position, Property, Token, TokenKind, Value, parse,
    tokenize,
};
