use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};
use tempest_lsp::workspace_edit::new_file_uri;

use crate::event::{PromptPart, ProposedEdit, ToolKind, ToolStatus, TurnEnd};

pub(super) const VERSION: u16 = 1;

pub(super) fn initialize() -> Value {
    json!({
        "protocolVersion": VERSION,
        "clientCapabilities": {
            "fs": {"readTextFile": true, "writeTextFile": true},
            "terminal": false
        },
        "clientInfo": {"name": "tempest", "title": "Tempest", "version": env!("CARGO_PKG_VERSION")}
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Initialized {
    pub protocol_version: u16,
    #[serde(default)]
    pub agent_capabilities: Capabilities,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(super) struct Capabilities {
    #[serde(default)]
    pub load_session: bool,
    #[serde(default)]
    pub prompt_capabilities: PromptCapabilities,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(super) struct PromptCapabilities {
    #[serde(default)]
    pub embedded_context: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct NewSession {
    pub session_id: String,
}

pub(super) fn prompt(
    root: &Path,
    id: &str,
    parts: Vec<PromptPart>,
    embedded_context: bool,
) -> Value {
    let prompt: Vec<_> = parts
        .into_iter()
        .map(|part| match part {
            PromptPart::Text(text) => json!({"type": "text", "text": text}),
            PromptPart::FileRef { path } => {
                let name = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .display()
                    .to_string();
                match new_file_uri(&root.join(&path)) {
                    Ok(uri) => json!({"type": "resource_link", "name": name, "uri": uri}),
                    Err(_) => json!({"type": "text", "text": name}),
                }
            }
            PromptPart::FileContent { path, text } => {
                if embedded_context && let Ok(uri) = new_file_uri(&root.join(&path)) {
                    json!({"type": "resource", "resource": {"uri": uri, "text": text}})
                } else {
                    let name = path.strip_prefix(root).unwrap_or(&path).display();
                    json!({"type": "text", "text": format!("{name}:\n{text}")})
                }
            }
        })
        .collect();
    json!({"sessionId": id, "prompt": prompt})
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PromptResult {
    pub stop_reason: StopReason,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum StopReason {
    EndTurn,
    Cancelled,
    MaxTokens,
    MaxTurnRequests,
    Refusal,
}

impl From<StopReason> for TurnEnd {
    fn from(reason: StopReason) -> Self {
        match reason {
            StopReason::EndTurn => Self::EndTurn,
            StopReason::Cancelled => Self::Cancelled,
            StopReason::MaxTokens => Self::Error("The ACP agent reached its token limit.".into()),
            StopReason::MaxTurnRequests => {
                Self::Error("The ACP agent reached its request limit.".into())
            }
            StopReason::Refusal => Self::Error("The ACP agent declined the prompt.".into()),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SessionUpdate {
    pub session_id: String,
    pub update: SessionChange,
}

#[derive(Deserialize)]
#[serde(tag = "sessionUpdate", rename_all = "snake_case")]
pub(super) enum SessionChange {
    AgentMessageChunk {
        content: MessageContent,
    },
    AgentThoughtChunk {
        content: MessageContent,
    },
    ToolCall(Tool),
    ToolCallUpdate(Tool),
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum MessageContent {
    Text {
        text: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Tool {
    pub tool_call_id: String,
    pub title: Option<String>,
    pub kind: Option<Kind>,
    pub status: Option<Status>,
    pub content: Option<Vec<ToolContent>>,
    #[serde(default)]
    pub locations: Vec<Location>,
    raw_input: Option<Value>,
}

impl Tool {
    pub(super) fn input_detail(&self) -> Option<String> {
        self.command()
            .map(str::to_owned)
            .or_else(|| self.raw_input.as_ref().map(Value::to_string))
    }

    pub(super) fn command(&self) -> Option<&str> {
        self.raw_input.as_ref()?.get("command")?.as_str()
    }

    pub(super) fn path(&self) -> Option<&Path> {
        self.paths().next()
    }

    pub(super) fn paths(&self) -> impl Iterator<Item = &Path> {
        let diffs = self.content.iter().flatten().filter_map(|item| match item {
            ToolContent::Diff { path, .. } => Some(path.as_path()),
            _ => None,
        });
        let locations = self
            .locations
            .iter()
            .map(|location| location.path.as_path());
        let input = self.raw_input.as_ref().and_then(|input| {
            input["path"]
                .as_str()
                .or_else(|| input["file_path"].as_str())
                .map(Path::new)
        });
        diffs.chain(locations).chain(input)
    }
}

#[derive(Deserialize)]
pub(super) struct Location {
    path: PathBuf,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Kind {
    Read,
    Search,
    Edit,
    Delete,
    Move,
    Execute,
    #[serde(other)]
    Other,
}

impl From<Kind> for ToolKind {
    fn from(kind: Kind) -> Self {
        match kind {
            Kind::Read | Kind::Search => Self::Read,
            Kind::Edit | Kind::Delete | Kind::Move => Self::Edit,
            Kind::Execute => Self::Run,
            Kind::Other => Self::Other,
        }
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Status {
    Pending,
    InProgress,
    Completed,
    Failed,
}

impl From<Status> for ToolStatus {
    fn from(status: Status) -> Self {
        match status {
            Status::Pending => Self::Pending,
            Status::InProgress => Self::InProgress,
            Status::Completed => Self::Completed,
            Status::Failed => Self::Failed,
        }
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub(super) enum ToolContent {
    Diff {
        path: PathBuf,
        old_text: Option<String>,
        new_text: String,
    },
    Content {
        content: MessageContent,
    },
    #[serde(other)]
    Other,
}

pub(super) fn tool_edit(content: &[ToolContent]) -> Option<(&Path, &Option<String>, &str)> {
    tool_edits(content).next()
}

pub(super) fn tool_edits(
    content: &[ToolContent],
) -> impl Iterator<Item = (&Path, &Option<String>, &str)> {
    content.iter().filter_map(|item| match item {
        ToolContent::Diff {
            path,
            old_text,
            new_text,
        } => Some((path.as_path(), old_text, new_text.as_str())),
        _ => None,
    })
}

pub(super) fn proposed_edit(
    content: &[ToolContent],
    display_path: impl FnOnce(&Path) -> PathBuf,
) -> Option<ProposedEdit> {
    let (path, old_text, new_text) = tool_edit(content)?;
    Some(ProposedEdit {
        path: display_path(path),
        old_text: old_text.clone(),
        new_text: new_text.into(),
    })
}

pub(super) fn tool_detail(content: &[ToolContent]) -> Option<String> {
    content.iter().find_map(|item| match item {
        ToolContent::Content {
            content: MessageContent::Text { text },
        } => Some(text.clone()),
        _ => None,
    })
}
