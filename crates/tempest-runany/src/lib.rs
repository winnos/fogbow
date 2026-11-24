//! Command discovery and execution for Tempest's Run Anything feature.

mod catalog;
mod history;
mod input;

pub use catalog::{Catalog, CatalogScript};
pub use history::{EntryKind, HISTORY_LIMIT, History, HistoryEntry};
pub use input::{Input, parse};
