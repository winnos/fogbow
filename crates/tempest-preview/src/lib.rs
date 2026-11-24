//! Local project preview server for Tempest.

mod browser;
mod mime;
mod port;
mod reload;
mod route;
mod server;
mod watch;

pub use browser::{BrowserCommand, BrowserError, Platform, browser_command, launch};
pub use port::{PORT_WINDOW, preferred_port};
pub use server::PreviewServer;
pub use watch::PreviewEvent;

use std::{fmt, io};

#[derive(Debug)]
pub enum PreviewError {
    Root(io::Error),
    NoFreePort,
    Io(io::Error),
    Watch(tempest_project::WatchError),
}

impl fmt::Display for PreviewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Root(error) => write!(f, "Invalid preview root: {error}"),
            Self::NoFreePort => f.write_str("No free port in the preview window"),
            Self::Io(error) => write!(f, "Preview server failed: {error}"),
            Self::Watch(error) => write!(f, "Preview watcher failed: {error}"),
        }
    }
}

impl std::error::Error for PreviewError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Root(error) | Self::Io(error) => Some(error),
            Self::Watch(error) => Some(error),
            Self::NoFreePort => None,
        }
    }
}
