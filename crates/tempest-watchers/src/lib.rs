//! Project rules that run tools when matching files change.

mod config;
mod engine;
mod filter;
mod lines;
mod macros;

pub use config::{Rule, WatchersError, load_rules};
pub use engine::{Failure, WatcherEvent, Watchers};
pub use filter::Problem;
pub use macros::expand_output_paths;

mod write;
pub use write::{RuleFile, save_rules, validate_output_filter};
