//! Jest, Vitest, Karma, Mocha, Playwright and Cypress test runners for Tempest.

mod command;
mod coverage;
mod cypress;
mod detect;
mod discover;
mod karma;
mod report;
mod reporter;
#[cfg(unix)]
mod run;
mod tree;

pub use command::PlaywrightFailureGroup;
pub use command::playwright_cli;
pub use command::{
    DEBUG_TEST_TIMEOUT_MS, RunnerOptions, Scope, arguments, debug_command, name_filter,
};
pub use coverage::{
    BranchHits, Coverage, FileCoverage, LineHits, LineState, parse_istanbul, parse_lcov,
};
pub use detect::PLAYWRIGHT_CONFIG_EXTENSIONS;
pub use detect::{
    ConfigCache, DetectError, Runner, RunnerKind, detect, detect_all, runner_for_file,
};
pub use discover::{list_tests, list_tests_for};
pub use report::{Attachment, FileReport, ProjectOutcome, Report, TestReport, parse_report};
pub use reporter::{MARKER_ENV, REPORT_ENV, StreamSplitter, reporter_source};
#[cfg(unix)]
pub use run::{
    RemoteTestError, TestError, TestKiller, TestRequest, TestRun, playwright_projects, run, run_on,
};
pub use tree::{
    Failure, FileNode, Location, Modifier, NodeKind, StackLine, Status, TestEvent, TestNode,
    TestTree, TreeNode,
};

pub mod pytest;

#[cfg(unix)]
pub use run::run_pytest_with_interpreter;

pub mod libtest;

mod discover_rust;
pub use detect::detect_cargo;

mod cargo;
pub use cargo::{CargoTarget, CargoTargetKind};
