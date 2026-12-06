//! Shared process execution for Tempest.

mod collect;
mod path;
pub mod ports;
pub mod power;
#[cfg(unix)]
pub mod pty;
#[cfg(unix)]
mod spawn;
#[cfg(unix)]
mod stream;
#[cfg(unix)]
mod unix;

use std::{ffi::OsString, fmt, io, path::PathBuf, process::Command};

pub use collect::{Collected, Limits, Termination, collect, collect_cancellable};
pub use path::{find_executable, find_executable_in};
#[cfg(unix)]
pub use spawn::{ChildPid, PipedChild, SpawnStdin, spawn_clean};
#[cfg(unix)]
pub use stream::{Event, ExitStatus, Killer, Running, spawn};

/// Program, arguments and changes to the inherited environment.
pub struct Spec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
    pub env_remove: Vec<OsString>,
}

impl Spec {
    fn assert_valid_env(&self) {
        debug_assert!(
            self.env
                .iter()
                .all(|(name, _)| !self.env_remove.contains(name)),
            "a variable cannot be set and removed"
        );
    }

    fn command(&self) -> Command {
        self.assert_valid_env();
        let mut command = Command::new(&self.program);
        command
            .args(&self.args)
            .current_dir(&self.cwd)
            .envs(self.env.iter().map(|(key, value)| (key, value)));
        for name in &self.env_remove {
            command.env_remove(name);
        }
        command
    }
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

pub use collect::collect_with_cancel_check;
#[cfg(unix)]
pub use stream::spawn_merged;
