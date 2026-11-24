//! Command discovery and execution for Tempest's Run Anything feature.

mod catalog;
mod config;
#[cfg(unix)]
mod execute;
mod history;
mod input;
mod suggest;

pub use catalog::{Catalog, CatalogScript};
pub use config::{RunConfiguration, Target};
#[cfg(unix)]
pub use execute::{ExecuteError, ExecuteRequest, Started, execute};
pub use history::{EntryKind, HISTORY_LIMIT, History, HistoryEntry};
pub use input::{Input, parse};
pub use suggest::{Query, Source, Suggestion, suggest};
