//! Database tools for Tempest.

#![deny(missing_debug_implementations)]

mod error;
mod gate;
mod private;
mod secret;
mod sources;

pub use error::Error;
pub use gate::{Admission, Gate, SafeMode};
pub use private::{Credentials, PrivateStore};
pub use secret::Secret;
pub use sources::{DataSource, EngineKind, Sources, Tls};
