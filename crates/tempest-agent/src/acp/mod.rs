//! Agent Client Protocol v1 over a local subprocess.

#[cfg(unix)]
pub(crate) mod client;
#[cfg(unix)]
mod host;
mod paths;
#[cfg(unix)]
mod types;

#[cfg(unix)]
pub use host::FsHost;
pub use paths::{Refusal, confine};
