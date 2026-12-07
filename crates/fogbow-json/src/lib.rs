//! JSON language services for Fogbow.

mod catalog;
mod complete;
mod diagnostic;
mod hover;
mod resolve;
mod schema;
pub mod syntax;
mod validate;

pub use catalog::{BundledSchema, bundled, bundled_by_name, bundled_for_uri, canonical_schema_uri};
pub use complete::{CompletionItem, CompletionKind, Documentation, complete};
pub use diagnostic::{Diagnostic, Severity};
pub use hover::{Hover, hover};
pub use resolve::{Mapping, Mappings, Resolved, Resolver, SchemaSource, document_schema_reference};
pub use schema::{Draft, SchemaError, SchemaId, SchemaSet};
pub use syntax::{
    Document, LineIndex, Mode, Node, NodeKind, Position, Property, Token, TokenKind, Value, parse,
    tokenize,
};
pub use validate::validate;
