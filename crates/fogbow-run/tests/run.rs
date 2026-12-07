#[cfg(unix)]
use fogbow_interpreter::{Endpoint, InterpreterEnv};

#[path = "run/config.rs"]
mod config;
#[cfg(unix)]
#[path = "run/execute.rs"]
mod execute;
#[path = "run/manager.rs"]
mod manager;
#[cfg(unix)]
#[path = "run/remote.rs"]
mod remote;
#[path = "run/scripts.rs"]
mod scripts;
#[cfg(unix)]
#[path = "../../fogbow-interpreter/tests/support/mod.rs"]
mod support;
#[path = "run/typescript.rs"]
mod typescript;

#[path = "run/install.rs"]
mod install;

#[path = "run/angular.rs"]
mod angular;

#[path = "run/cargo.rs"]
mod cargo;
#[cfg(unix)]
#[path = "run/python.rs"]
mod python;

#[path = "run/legacy_config.rs"]
mod legacy_config;
