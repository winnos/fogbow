//! Docker Engine connections and operations for Tempest.

mod connection;
mod error;

pub use connection::{DiscoveryEnv, Endpoint, TlsFiles, existing_sockets};
pub use error::DockerError;
