#[cfg(unix)]
use tempest_interpreter::{Endpoint, InterpreterEnv};

#[path = "test/command.rs"]
mod command;
#[path = "test/coverage.rs"]
mod coverage;
#[cfg(unix)]
#[path = "test/cypress.rs"]
mod cypress;
#[path = "test/detect.rs"]
mod detect;
#[path = "test/discover.rs"]
mod discover;
#[cfg(unix)]
#[path = "test/real.rs"]
mod real;
#[cfg(unix)]
#[path = "test/remote.rs"]
mod remote;
#[path = "test/report.rs"]
mod report;
#[path = "test/reporter.rs"]
mod reporter;
#[cfg(unix)]
#[path = "test/run.rs"]
mod run;
#[cfg(unix)]
#[path = "../../tempest-interpreter/tests/support/mod.rs"]
mod support;
#[path = "test/tree.rs"]
mod tree;

#[path = "test/libtest.rs"]
mod libtest;
#[cfg(unix)]
#[path = "test/pytest.rs"]
mod pytest;
