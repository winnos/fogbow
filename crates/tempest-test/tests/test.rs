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
#[path = "test/report.rs"]
mod report;
#[path = "test/reporter.rs"]
mod reporter;
#[cfg(unix)]
#[path = "test/run.rs"]
mod run;
#[path = "test/tree.rs"]
mod tree;
