//! Request-file parsing and execution for Tempest's HTTP client.

mod parse;

pub use parse::{
    Body, Directives, ParseError, ParsedRequest, RequestEntry, RequestFile, Unsupported, parse,
};
