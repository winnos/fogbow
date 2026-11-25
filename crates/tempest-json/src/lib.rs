//! JSON language services for Tempest.

mod catalog;
mod complete;
mod diagnostic;
mod schema;
pub mod syntax;
mod validate;

pub use catalog::{BundledSchema, bundled, bundled_for_uri};
pub use complete::{CompletionItem, CompletionKind, Documentation, complete};
pub use diagnostic::{Diagnostic, Severity};
pub use schema::{Draft, SchemaError, SchemaId, SchemaSet};
pub use syntax::{
    Document, LineIndex, Mode, Node, NodeKind, Position, Property, Token, TokenKind, Value, parse,
    tokenize,
};
pub use validate::validate;
