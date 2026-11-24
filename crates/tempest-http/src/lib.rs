//! Request-file parsing and execution for Tempest's HTTP client.

mod client;
mod curl;
mod env;
mod history;
mod parse;
mod redact;
mod redirect;
mod resolve;
mod run;
mod run_buffer;
mod script;
mod timeout;
mod tls;

pub use script::{
    HandlerOutcome, ScriptError, ScriptErrorKind, TestResult, run_pre_request, run_response_handler,
};

pub use client::{
    Canceller, CollectedResponse, EVENT_CAPACITY, Event, Exchange, Head, HttpClient, HttpError,
    RETAINED_BODY_CAPACITY, Timings,
};
pub use curl::{CurlError, export_curl, import_curl};
pub use env::{EnvError, EnvValue, Environments, TlsOptions};
pub use history::{
    HISTORY_BODY_CAPACITY, HISTORY_ENTRIES, History, HistoryEntry, HistoryRequest, HistoryResponse,
    HistoryTest,
};
pub use resolve::{
    RedirectPolicy, ResolveContext, ResolveError, ResolvedRequest, RunOptions, SensitiveField,
    SensitiveSpan, Variables, resolve,
};
pub use run::{RunError, RunEvent, RunHandle, Session};

pub use parse::{
    Body, Directives, ParseError, ParsedRequest, RequestEntry, RequestFile, Unsupported, parse,
};
