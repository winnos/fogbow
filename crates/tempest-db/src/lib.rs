//! Database tools for Tempest.

#![deny(missing_debug_implementations)]

mod engine;
mod error;
mod gate;
mod private;
mod secret;
mod service;
mod session;
mod sources;
mod split;

pub use error::Error;
pub use gate::{Admission, Gate};
pub use private::{Credentials, PrivateStore};
pub use secret::Secret;
pub use service::{SafeMode, Service, live_threads};
pub use session::Session;
pub use sources::{DataSource, EngineKind, Sources, Tls};
pub use split::{Dialect, Statement, split};
