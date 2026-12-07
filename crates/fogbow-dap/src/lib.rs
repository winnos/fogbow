//! Debug Adapter Protocol client and session state for Fogbow.

#[cfg(unix)]
mod connection;
mod event;
#[cfg(all(test, unix))]
mod fake;
pub mod framing;
#[cfg(unix)]
mod js_logpoint;
#[cfg(unix)]
mod launch;
mod locate;
pub mod protocol;
#[cfg(unix)]
mod session;
mod state;

mod inspect;

#[cfg(unix)]
pub use connection::{Pending, RequestError};
pub use event::{EndReason, OutputCategory, SessionEvent, SessionId};
#[cfg(unix)]
pub use launch::{AttachConfig, DEFAULT_ATTACH_PORT, LaunchConfig, LaunchTarget};
pub use locate::{JS_DEBUG_ENV, JsDebug, LocateError, js_debug_env, locate};
pub use protocol::completion_range;
#[cfg(unix)]
pub use session::{EvaluateContext, Session, SessionError, SessionShutdown};
pub use state::{DebugState, Evaluation, MAX_OUTPUT_ENTRIES, OutputEntry, SessionState, Stopped};

pub use inspect::{
    Inspector, InspectorPort, InspectorProcess, ProcessFacts, candidates, inspector,
    normalise_host, parse_target, process_facts, scan,
};

#[cfg(unix)]
mod browser;
#[cfg(unix)]
pub use browser::{BrowserKind, candidates as browser_candidates, discover};
#[cfg(unix)]
pub use launch::{BrowserConfig, BrowserRequest, BrowserTarget};

/// The default Chromium remote debugging port used for browser attach.
pub const DEFAULT_BROWSER_ATTACH_PORT: u16 = 9222;

#[cfg(unix)]
pub use launch::python::{PythonConfig, PythonTarget, probe_debugpy};
