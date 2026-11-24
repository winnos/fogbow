//! Debug Adapter Protocol client and session state for Tempest.

#[cfg(unix)]
mod connection;
mod event;
pub mod framing;
mod locate;
pub mod protocol;
mod state;

#[cfg(unix)]
pub use connection::{Pending, RequestError};
pub use event::{EndReason, OutputCategory, SessionEvent, SessionId};
pub use locate::{JS_DEBUG_ENV, JsDebug, LocateError, locate};
pub use state::{DebugState, Evaluation, MAX_OUTPUT_ENTRIES, OutputEntry, SessionState, Stopped};
