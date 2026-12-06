//! Process and protocol support for external coding agents.

#[cfg(unix)]
pub mod acp;
pub mod claude;
pub mod discovery;
pub mod event;
pub mod ndjson;
pub mod preset;
#[cfg(unix)]
pub mod process;
#[cfg(unix)]
pub mod session;
