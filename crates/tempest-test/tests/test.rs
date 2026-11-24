#[path = "test/command.rs"]
mod command;
#[path = "test/detect.rs"]
mod detect;
#[path = "test/discover.rs"]
mod discover;
#[path = "test/report.rs"]
mod report;
#[path = "test/reporter.rs"]
mod reporter;
#[cfg(unix)]
#[path = "test/run.rs"]
mod run;
#[path = "test/tree.rs"]
mod tree;
