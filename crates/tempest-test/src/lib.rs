//! Jest and Vitest discovery, execution and result tree for Tempest.

mod detect;
mod report;
mod tree;

pub use detect::{DetectError, Runner, RunnerKind, detect};
pub use report::{FileReport, Report, TestReport, parse_report};
pub use tree::{
    Failure, FileNode, Location, Modifier, NodeKind, Status, TestEvent, TestNode, TestTree,
    TreeNode,
};
