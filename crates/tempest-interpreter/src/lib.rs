#![cfg(unix)]

#[cfg(test)]
extern crate self as tempest_interpreter;

mod endpoint;
mod error;
mod model;
mod path_map;
mod remote;
mod running;
mod script;
mod wrap;

#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod support;

pub use endpoint::Endpoint;
pub use error::InterpreterError;
pub use model::{Interpreter, RemoteCommand};
pub use path_map::{PathError, PathMap};
pub use remote::{InterpreterEnv, Remote};
pub use running::{RemoteKiller, RemoteRunning};
