//! Events shared by the external agent adapters and the chat model.

use std::{path::PathBuf, process::ExitStatus};

use serde::{Deserialize, Serialize};

pub const APPLIED_WITHOUT_ASKING: &str =
    "Applied without asking (allowed by the agent's own settings)";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentEvent {
    SessionReady {
        session_id: String,
        can_load: bool,
    },
    TextDelta(String),
    TextBreak,
    ThoughtDelta(String),
    ToolCall {
        id: String,
        kind: ToolKind,
        title: String,
        subject: Option<ToolSubject>,
        detail: Option<String>,
        edit: Option<ProposedEdit>,
    },
    ToolUpdate {
        id: String,
        status: ToolStatus,
        detail: Option<String>,
        /// If present, replace the previous diff, including clearing it.
        edit: Option<Option<ProposedEdit>>,
    },
    AppliedEdit {
        id: String,
        title: String,
        edit: Option<ProposedEdit>,
    },
    PermissionRequest {
        request_id: String,
        tool: ToolKind,
        title: String,
        detail: Option<String>,
        edit: Option<ProposedEdit>,
    },
    MultiEditPermission {
        request_id: String,
        title: String,
        detail: Option<String>,
        edits: Vec<ProposedEdit>,
    },
    PermissionCancelled {
        request_id: String,
    },
    EditDecision {
        request_id: String,
        decision: Decision,
    },
    FileChanged(PathBuf),
    FileWriteWarning(PathBuf),
    WriteRequest {
        request_id: String,
        edit: ProposedEdit,
    },
    TurnEnd(TurnEnd),
    Exited {
        status: Option<ExitStatus>,
        stderr_tail: Vec<u8>,
    },
    ProtocolError(String),
    ResumeFailed(String),
    AuthRequired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Read,
    Edit,
    Run,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolSubject {
    Path(PathBuf),
    Command(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposedEdit {
    pub path: PathBuf,
    pub old_text: Option<String>,
    pub new_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnEnd {
    EndTurn,
    Cancelled,
    StoppedRestarted,
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptPart {
    Text(String),
    FileRef { path: PathBuf },
    FileContent { path: PathBuf, text: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Deny { message: String },
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PermissionMode {
    #[default]
    Ask,
    FullAccess,
}
