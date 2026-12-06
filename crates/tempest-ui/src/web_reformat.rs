//! Formatter availability for an attached web document.
use crate::{foundation::Foundation, state::documents::Document};
use tempest_lsp::{lifecycle::State, web::ServerKind};

pub(crate) const UNAVAILABLE: &str = "The web language server cannot format this file";
pub(crate) const NO_RANGE_FORMATTING: &str = "The web language server cannot format a selection";

impl Foundation {
    pub(crate) fn web_formatter_unavailable(&self, kind: ServerKind) -> &str {
        if kind == ServerKind::Rust {
            match self.web_server_state(kind) {
                Some(State::NotFound(reason) | State::Stopped(reason)) => return reason,
                Some(State::Starting) => return "rust-analyzer is starting",
                Some(State::Ready { .. }) => (),
                None => return "rust-analyzer is not running",
            }
        }
        UNAVAILABLE
    }

    pub(crate) fn web_formatter_available(&self, doc: &Document) -> bool {
        if crate::python_status::is_python(&doc.path) {
            return self.ruff_formatter_available(doc);
        }
        self.web_document_server(doc.id)
            .is_some_and(|(_, connection, _, _)| {
                let selection = doc
                    .selections
                    .selections
                    .iter()
                    .any(|selection| !selection.is_empty());
                if selection {
                    connection.capabilities.range_formatting
                } else {
                    connection.capabilities.formatting
                }
            })
    }
}
