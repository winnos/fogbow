//! Command discovery and execution for Fogbow's Run Anything feature.

mod catalog;
#[cfg(unix)]
mod execute;
mod history;
mod input;
mod suggest;

pub use catalog::{Catalog, CatalogScript};
#[cfg(unix)]
pub use execute::{ExecuteError, ExecuteRequest, Started, execute, execute_with_env};
pub use fogbow_run::{RunConfiguration, Target};
pub use history::{EntryKind, HISTORY_LIMIT, History, HistoryEntry};
pub use input::{Input, parse};
pub use suggest::{Query, Source, Suggestion, suggest};
