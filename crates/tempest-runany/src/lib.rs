//! Command discovery and execution for Tempest's Run Anything feature.

mod catalog;
mod config;
mod history;
mod input;
mod suggest;

pub use catalog::{Catalog, CatalogScript};
pub use config::{RunConfiguration, Target};
pub use history::{EntryKind, HISTORY_LIMIT, History, HistoryEntry};
pub use input::{Input, parse};
pub use suggest::{Query, Source, Suggestion, suggest};
