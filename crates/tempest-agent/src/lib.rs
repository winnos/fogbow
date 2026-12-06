//! Process and protocol support for external coding agents.

pub mod discovery;
pub mod ndjson;
pub mod preset;
#[cfg(unix)]
pub mod process;
