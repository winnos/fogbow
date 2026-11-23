//! Shared process execution for Tempest.

mod collect;
mod path;

use std::{ffi::OsString, fmt, io, path::PathBuf};

pub use collect::{Collected, Limits, Termination, collect};
pub use path::find_executable;

/// Program, arguments and changes to the inherited environment.
pub struct Spec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
    pub env_remove: Vec<OsString>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

impl fmt::Display for Stream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Stdout => "stdout",
            Self::Stderr => "stderr",
        })
    }
}

#[derive(Debug)]
pub enum ProcessError {
    Spawn(io::Error),
    TimedOut,
    OutputLimit(Stream),
    Io(io::Error),
    ThreadPanicked,
}

impl fmt::Display for ProcessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Spawn(error) | Self::Io(error) => error.fmt(f),
            Self::TimedOut => f.write_str("Tool timed out"),
            Self::OutputLimit(stream) => write!(f, "Tool {stream} exceeded its output limit"),
            Self::ThreadPanicked => f.write_str("Tool I/O thread panicked"),
        }
    }
}

impl std::error::Error for ProcessError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Spawn(error) | Self::Io(error) => Some(error),
            _ => None,
        }
    }
}
