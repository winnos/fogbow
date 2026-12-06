//! Process and protocol support for external coding agents.

pub mod acp;
pub use acp::confine;
pub mod claude;
pub mod discovery;
pub mod event;
pub mod ndjson;
pub mod preset;
#[cfg(unix)]
pub mod process;
#[cfg(unix)]
pub mod session;
