//! Snapshot-based workspace edits and their undo history, independent of the UI.
mod apply;
mod history;
mod plan;
mod preview;

pub(crate) use apply::write_agent_file;
pub use apply::{Application, ApplyError, SaveRequest};
pub(crate) use apply::{CompletedRename, RenameBaseline, SaveCompletion};
pub use history::{Direction, Entry, WorkspaceHistory};
pub use plan::{
    Conflict, EditPlan, FileKey, FilePlan, FsOp, PlanError, Sources, Target,
    line_endings_round_trip, resolve, resolve_bytes, resolve_with_source,
};
pub(crate) use plan::{DeleteBaseline, SourceVersions};
pub use preview::{Preview, PreviewDiff, Row};

#[cfg(test)]
mod tests;

pub use plan::resolve_byte_files_with;
