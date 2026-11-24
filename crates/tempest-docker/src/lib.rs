//! Docker Engine connections and operations for Tempest.

mod api;
mod auth;
mod cli;
mod compose;
mod connection;
mod context;
mod error;
mod exec;
mod image;
mod lifecycle;
mod list;
mod logs;
mod model;
mod stream;
mod tls;
mod transport;
mod tunnel;

pub use api::{Docker, DockerEnv};
pub use compose::{ComposeProject, compose_projects};
pub use connection::{DiscoveryEnv, Endpoint, TlsFiles, existing_sockets};
pub use context::{ContextSummary, contexts, default_endpoint};
pub use error::DockerError;
pub use exec::ExecRequest;
pub use image::{Progress, ProgressEvent};
pub use lifecycle::RemoveOptions;
pub use logs::{LogEvent, Logs, Tail};
pub use model::{Container, Image, Network, Port, Volume};
pub use stream::Receiver;
