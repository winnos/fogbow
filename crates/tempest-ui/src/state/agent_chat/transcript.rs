//! Ordered conversation rows and pending decisions for one agent session.

use std::{
    collections::{HashMap, VecDeque},
    ops::Range,
    path::{Component, PathBuf},
};

use serde::{Deserialize, Serialize};
use tempest_agent::{
    event::{
        APPLIED_WITHOUT_ASKING, AgentEvent, Decision, ProposedEdit, ToolKind, ToolStatus,
        ToolSubject, TurnEnd,
    },
    preset::AgentId,
};
use tempest_diff::{LineKind, diff_lines};

use super::segments::Segmenter;
use crate::state::markdown::INPUT_LIMIT;

pub const ITEM_LIMIT: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Idle,
    Working,
    ReadOnly,
    Exited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestStatus {
    Pending,
    Accepted,
    Rejected,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CardStatus {
    Tool(ToolStatus),
    Request(RequestStatus),
    Applied,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Footer {
    Stopped,
    StoppedRestarted,
    Error,
    Exited,
    ResumeFailed,
    AuthRequired,
    WriteWarning,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct EditSummary {
    pub path: PathBuf,
    pub added: usize,
    pub removed: usize,
}

/// The only row fields allowed in a saved transcript.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Content {
    User {
        text: String,
        chips: Vec<String>,
    },
    Markdown {
        text: String,
        plain: bool,
    },
    Card {
        kind: ToolKind,
        title: String,
        status: CardStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diff: Option<EditSummary>,
    },
    Footer {
        kind: Footer,
    },
}

/// Live diagnostics, tool bodies and request IDs have no serialization path.
#[derive(Debug, Clone)]
pub struct Item {
    pub content: Content,
    pub subject: Option<ToolSubject>,
    pub detail: Option<String>,
    pub edit: Option<ProposedEdit>,
    pub additional_edits: Vec<ProposedEdit>,
    pub request_id: Option<String>,
}

impl Item {
    fn new(content: Content) -> Self {
        Self {
            content,
            subject: None,
            detail: None,
            edit: None,
            additional_edits: Vec::new(),
            request_id: None,
        }
    }

    fn card(
        kind: ToolKind,
        title: String,
        status: CardStatus,
        detail: Option<String>,
        edit: Option<ProposedEdit>,
    ) -> Self {
        Self {
            detail,
            edit,
            ..Self::new(Content::Card {
                kind,
                title,
                status,
                diff: None,
            })
        }
    }

    pub fn saved_content(&self) -> Content {
        let mut content = self.content.clone();
        if let Content::Card {
            kind,
            title,
            diff,
            status,
        } = &mut content
            && !(*status == CardStatus::Applied && title == APPLIED_WITHOUT_ASKING)
        {
            let path = match &self.subject {
                Some(ToolSubject::Path(path)) => Some(path),
                _ => self
                    .edit
                    .as_ref()
                    .map(|edit| &edit.path)
                    .or_else(|| diff.as_ref().map(|summary| &summary.path)),
            };
            *title = match path.filter(|path| {
                !path.as_os_str().is_empty()
                    && path
                        .components()
                        .all(|part| matches!(part, Component::Normal(_)))
            }) {
                Some(path) => path.display().to_string(),
                None => match kind {
                    ToolKind::Read => "Read a file",
                    ToolKind::Edit => "Edit file",
                    ToolKind::Run => "Ran a command",
                    ToolKind::Other => "Tool call",
                }
                .into(),
            };
        }
        if let Content::Card { diff, .. } = &mut content
            && let Some(edit) = &self.edit
            && !edit.path.as_os_str().is_empty()
            && edit
                .path
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
        {
            let (mut added, mut removed) = (0, 0);
            for line in diff_lines(
                edit.old_text.as_deref().unwrap_or_default().as_bytes(),
                edit.new_text.as_bytes(),
            )
            .into_iter()
            .flat_map(|hunk| hunk.lines)
            {
                match line.kind {
                    LineKind::Added => added += 1,
                    LineKind::Removed => removed += 1,
                    LineKind::Context => {}
                }
            }
            *diff = Some(EditSummary {
                path: edit.path.clone(),
                added,
                removed,
            });
        }
        content
    }

    pub fn edits(&self) -> impl Iterator<Item = &ProposedEdit> {
        self.edit.iter().chain(&self.additional_edits)
    }
}

/// Remove rows from the front first. Remaining indices are in the new list.
#[derive(Debug, PartialEq, Eq)]
pub struct Change {
    pub dropped: usize,
    pub appended: Range<usize>,
    pub updated: Vec<usize>,
}

#[derive(Clone)]
pub struct Session {
    pub agent: AgentId,
    pub agent_session_id: Option<String>,
    pub can_load: bool,
    pub status: Status,
    pub title: Option<String>,
    items: VecDeque<Item>,
    dropped: usize,
    text_open: bool,
    segmenter: Segmenter,
    // Absolute row positions stay valid across front eviction.
    tools: HashMap<String, usize>,
    pending: HashMap<String, usize>,
}

impl Session {
    pub fn new(agent: AgentId) -> Self {
        Self {
            agent,
            agent_session_id: None,
            can_load: false,
            status: Status::Idle,
            title: None,
            items: VecDeque::new(),
            dropped: 0,
            text_open: false,
            segmenter: Segmenter::default(),
            tools: HashMap::new(),
            pending: HashMap::new(),
        }
    }

    pub(super) fn restore(
        agent: AgentId,
        agent_session_id: Option<String>,
        can_load: bool,
        title: Option<String>,
        dropped: usize,
        items: Vec<Content>,
    ) -> Self {
        let can_load = can_load && agent_session_id.is_some();
        let status = if can_load {
            Status::Idle
        } else {
            Status::ReadOnly
        };
        let items = items
            .into_iter()
            .map(|mut content| {
                if let Content::Card { status, .. } = &mut content
                    && *status == CardStatus::Request(RequestStatus::Pending)
                {
                    *status = CardStatus::Request(RequestStatus::Cancelled);
                }
                Item::new(content)
            })
            .collect();
        Self {
            agent_session_id,
            can_load,
            status,
            title,
            dropped,
            items,
            ..Self::new(agent)
        }
    }

    pub fn items(&self) -> &VecDeque<Item> {
        &self.items
    }

    pub fn dropped(&self) -> usize {
        self.dropped
    }

    pub fn open_tail(&self) -> Option<usize> {
        self.text_open.then(|| self.items.len() - 1)
    }

    pub fn begin_turn(&mut self, text: String, chips: Vec<String>) -> Option<Change> {
        if matches!(self.status, Status::Working | Status::ReadOnly) {
            return None;
        }
        let before = self.bounds();
        self.status = Status::Working;
        self.title
            .get_or_insert_with(|| text.lines().next().unwrap_or_default().into());
        self.push(Item::new(Content::User { text, chips }));
        Some(self.change(before, Vec::new()))
    }

    /// Return the affected row only while this request can still be answered.
    pub fn decide(&mut self, request_id: &str, decision: &Decision) -> Option<usize> {
        let status = match decision {
            Decision::Allow => RequestStatus::Accepted,
            Decision::Deny { .. } => RequestStatus::Rejected,
        };
        self.settle(request_id, status)
            .map(|row| row - self.dropped)
    }

    pub fn cancel_pending(&mut self) -> Change {
        let before = self.bounds();
        let updated = self.drain_pending();
        self.change(before, updated)
    }

    pub fn apply(&mut self, event: AgentEvent) -> Change {
        let before = self.bounds();
        let mut updated = Vec::new();
        match event {
            AgentEvent::SessionReady {
                session_id,
                can_load,
            } => {
                self.agent_session_id = Some(session_id);
                self.can_load = can_load;
            }
            AgentEvent::TextDelta(delta) if !delta.is_empty() => {
                updated.extend(self.append_text(&delta));
            }
            AgentEvent::TextBreak => self.break_text(),
            AgentEvent::TextDelta(_) | AgentEvent::ThoughtDelta(_) => {}
            AgentEvent::ToolCall {
                id,
                kind,
                title,
                subject,
                detail,
                edit,
            } => {
                let mut card = Item::card(
                    kind,
                    title,
                    CardStatus::Tool(ToolStatus::Pending),
                    detail,
                    edit,
                );
                card.subject = subject;
                let row = self.push(card);
                self.tools.insert(id, row);
            }
            AgentEvent::ToolUpdate {
                id,
                status,
                detail,
                edit,
            } => {
                if let Some(&row) = self.tools.get(&id)
                    && let Some(item) = self.items.get_mut(row - self.dropped)
                    && let Content::Card {
                        status: current, ..
                    } = &mut item.content
                {
                    *current = CardStatus::Tool(status);
                    if detail.is_some() {
                        item.detail = detail;
                    }
                    if let Some(edit) = edit {
                        item.edit = edit;
                    }
                    updated.push(row);
                }
            }
            AgentEvent::AppliedEdit { title, edit, .. } => {
                self.push(Item::card(
                    ToolKind::Edit,
                    title,
                    CardStatus::Applied,
                    None,
                    edit,
                ));
            }
            AgentEvent::PermissionRequest {
                request_id,
                tool,
                title,
                detail,
                edit,
            } => {
                self.push_request(request_id, tool, title, detail, edit, &mut updated);
            }
            AgentEvent::MultiEditPermission {
                request_id,
                title,
                detail,
                edits,
            } => {
                let mut edits = edits.into_iter();
                self.push_request(
                    request_id,
                    ToolKind::Edit,
                    title,
                    detail,
                    edits.next(),
                    &mut updated,
                );
                self.items
                    .back_mut()
                    .unwrap()
                    .additional_edits
                    .extend(edits);
            }
            AgentEvent::WriteRequest { request_id, edit } => {
                self.push_request(
                    request_id,
                    ToolKind::Edit,
                    "Write file".into(),
                    None,
                    Some(edit),
                    &mut updated,
                );
            }
            AgentEvent::PermissionCancelled { request_id } => {
                updated.extend(self.settle(&request_id, RequestStatus::Cancelled));
            }
            AgentEvent::EditDecision {
                request_id,
                decision,
            } => {
                if let Some(index) = self.decide(&request_id, &decision) {
                    if let Decision::Deny { message } = decision {
                        let detail = &mut self.items[index].detail;
                        if let Some(existing) = detail {
                            if !existing.contains(&message) {
                                existing.push('\n');
                                existing.push_str(&message);
                            }
                        } else {
                            *detail = Some(message);
                        }
                    }
                    updated.push(self.dropped + index);
                }
            }
            AgentEvent::FileChanged(_) => {}
            AgentEvent::FileWriteWarning(path) => {
                self.footer(Footer::WriteWarning, Some(path.display().to_string()));
            }
            AgentEvent::TurnEnd(end) => {
                updated = self.finish_turn(Status::Idle);
                match end {
                    TurnEnd::EndTurn => {}
                    TurnEnd::Cancelled => self.footer(Footer::Stopped, None),
                    TurnEnd::StoppedRestarted => self.footer(Footer::StoppedRestarted, None),
                    TurnEnd::Error(reason) => self.footer(Footer::Error, Some(reason)),
                }
            }
            AgentEvent::Exited {
                status,
                stderr_tail,
            } => {
                let previous = self.status;
                updated = self.finish_turn(Status::Exited);
                if !matches!(previous, Status::ReadOnly | Status::Exited) {
                    let stderr = String::from_utf8_lossy(&stderr_tail);
                    let detail = match status {
                        Some(status) if !stderr.is_empty() => Some(format!("{status}\n{stderr}")),
                        Some(status) => Some(status.to_string()),
                        None if !stderr.is_empty() => Some(stderr.into_owned()),
                        None => None,
                    };
                    self.footer(Footer::Exited, detail);
                }
            }
            AgentEvent::ProtocolError(reason) => {
                updated = self.finish_turn(Status::Exited);
                if self.status != Status::ReadOnly {
                    self.footer(Footer::Error, Some(reason));
                }
            }
            AgentEvent::ResumeFailed(reason) => {
                updated = self.finish_turn(Status::ReadOnly);
                self.footer(Footer::ResumeFailed, Some(reason));
            }
            AgentEvent::AuthRequired => {
                updated = self.finish_turn(Status::Exited);
                self.footer(Footer::AuthRequired, None);
            }
        }
        self.change(before, updated)
    }

    fn bounds(&self) -> Range<usize> {
        self.dropped..self.dropped + self.items.len()
    }

    fn change(&self, before: Range<usize>, mut updated: Vec<usize>) -> Change {
        updated.retain(|row| *row >= self.dropped && *row < before.end);
        updated.iter_mut().for_each(|row| *row -= self.dropped);
        updated.sort_unstable();
        Change {
            dropped: (self.dropped - before.start).min(before.len()),
            appended: before.end.saturating_sub(self.dropped)..self.items.len(),
            updated,
        }
    }

    fn push(&mut self, item: Item) -> usize {
        self.break_text();
        self.push_item(item)
    }

    fn push_item(&mut self, item: Item) -> usize {
        let row = self.bounds().end;
        self.items.push_back(item);
        if self.items.len() > ITEM_LIMIT {
            self.items.pop_front();
            self.dropped += 1;
            self.tools.retain(|_, row| *row >= self.dropped);
            self.pending.retain(|_, row| *row >= self.dropped);
        }
        row
    }

    fn append_text(&mut self, delta: &str) -> Option<usize> {
        let row = self.bounds().end.saturating_sub(1);
        let mut updated = None;
        let mut tail = String::new();
        if self.text_open
            && let Some(Item {
                content: Content::Markdown { text, .. },
                ..
            }) = self.items.back_mut()
        {
            tail = std::mem::take(text);
            updated = Some(row);
        }
        let settled = self.segmenter.append(&mut tail, delta);
        self.text_open = !tail.is_empty();
        let mut rows = settled
            .into_iter()
            .chain(self.text_open.then_some(tail))
            .map(|text| Content::Markdown {
                plain: text.len() > INPUT_LIMIT,
                text,
            });
        if updated.is_some() {
            self.items.back_mut().unwrap().content = rows.next().unwrap();
        }
        for content in rows {
            self.push_item(Item::new(content));
        }
        updated
    }

    fn break_text(&mut self) {
        self.text_open = false;
        self.segmenter = Segmenter::default();
    }

    fn push_request(
        &mut self,
        request_id: String,
        kind: ToolKind,
        title: String,
        detail: Option<String>,
        edit: Option<ProposedEdit>,
        updated: &mut Vec<usize>,
    ) {
        updated.extend(self.settle(&request_id, RequestStatus::Cancelled));
        let mut item = Item::card(
            kind,
            title,
            CardStatus::Request(RequestStatus::Pending),
            detail,
            edit,
        );
        item.request_id = Some(request_id.clone());
        let row = self.push(item);
        self.pending.insert(request_id, row);
    }

    fn settle(&mut self, request_id: &str, outcome: RequestStatus) -> Option<usize> {
        let row = self.pending.remove(request_id)?;
        self.set_request_status(row, outcome);
        Some(row)
    }

    fn set_request_status(&mut self, row: usize, outcome: RequestStatus) {
        if let Some(Item {
            content: Content::Card { status, .. },
            ..
        }) = self.items.get_mut(row - self.dropped)
        {
            *status = CardStatus::Request(outcome);
        }
    }

    fn drain_pending(&mut self) -> Vec<usize> {
        let rows: Vec<_> = self.pending.drain().map(|(_, row)| row).collect();
        for &row in &rows {
            self.set_request_status(row, RequestStatus::Cancelled);
        }
        rows
    }

    fn finish_turn(&mut self, status: Status) -> Vec<usize> {
        if self.status != Status::ReadOnly {
            self.status = status;
        }
        self.break_text();
        self.tools.clear();
        self.drain_pending()
    }

    fn footer(&mut self, kind: Footer, detail: Option<String>) {
        self.push(Item {
            detail,
            ..Item::new(Content::Footer { kind })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn permission(id: &str) -> AgentEvent {
        AgentEvent::PermissionRequest {
            request_id: id.into(),
            tool: ToolKind::Run,
            title: "Run command".into(),
            detail: Some("ls".into()),
            edit: None,
        }
    }

    fn tool() -> AgentEvent {
        AgentEvent::ToolCall {
            id: "read".into(),
            kind: ToolKind::Read,
            title: "Read file".into(),
            subject: None,
            detail: None,
            edit: None,
        }
    }

    fn card_status(item: &Item) -> CardStatus {
        let Content::Card { status, .. } = item.content else {
            panic!("expected card");
        };
        status
    }

    #[test]
    fn text_turn_extends_the_tail_and_preserves_the_first_user_line_as_title() {
        let mut session = Session::new(AgentId::Claude);
        let change = session
            .begin_turn("Question\nMore".into(), vec!["lib.rs".into()])
            .unwrap();
        assert_eq!(change.appended, 0..1);
        assert_eq!(session.status, Status::Working);
        assert_eq!(
            session.apply(AgentEvent::TextDelta("An ".into())).appended,
            1..2
        );
        let change = session.apply(AgentEvent::TextDelta("answer".into()));
        assert_eq!(change.appended, 2..2);
        assert_eq!(change.updated, [1]);
        assert_eq!(
            session.items()[1].content,
            Content::Markdown {
                text: "An answer".into(),
                plain: false,
            }
        );
        session.apply(AgentEvent::TurnEnd(TurnEnd::EndTurn));
        assert_eq!(session.status, Status::Idle);
        session
            .begin_turn("Another question".into(), Vec::new())
            .unwrap();
        assert_eq!(session.title.as_deref(), Some("Question"));
    }

    #[test]
    fn thought_deltas_are_discarded_and_text_starts_again_after_breaks_and_tools() {
        let mut session = Session::new(AgentId::Claude);
        session.apply(AgentEvent::TextDelta("Let me read it.".into()));
        session.apply(AgentEvent::ThoughtDelta("thinking".into()));
        session.apply(tool());
        session.apply(AgentEvent::TextDelta("Now the fix:".into()));
        session.apply(AgentEvent::TextBreak);
        session.apply(AgentEvent::TextDelta("More text".into()));
        assert_eq!(session.items().len(), 4);
        for (row, text) in [
            (0, "Let me read it."),
            (2, "Now the fix:"),
            (3, "More text"),
        ] {
            assert_eq!(
                session.items()[row].content,
                Content::Markdown {
                    text: text.into(),
                    plain: false
                }
            );
        }
    }

    #[test]
    fn a_tool_update_finds_its_card_without_remeasuring_the_text_tail() {
        let mut session = Session::new(AgentId::Gemini);
        session.apply(tool());
        session.apply(AgentEvent::TextDelta("after".into()));
        let change = session.apply(AgentEvent::ToolUpdate {
            id: "read".into(),
            status: ToolStatus::Completed,
            detail: Some("result".into()),
            edit: None,
        });
        assert_eq!(change.updated, [0]);
        assert_eq!(
            card_status(&session.items()[0]),
            CardStatus::Tool(ToolStatus::Completed)
        );
        assert_eq!(session.items()[0].detail.as_deref(), Some("result"));
    }

    #[test]
    fn decisions_and_cancellation_each_settle_a_request_once() {
        let mut session = Session::new(AgentId::Claude);
        session.apply(permission("allow"));
        session.apply(permission("cancel"));
        assert_eq!(session.decide("allow", &Decision::Allow), Some(0));
        assert_eq!(session.decide("allow", &Decision::Allow), None);
        let change = session.apply(AgentEvent::PermissionCancelled {
            request_id: "cancel".into(),
        });
        assert_eq!(change.updated, [1]);
        assert_eq!(session.decide("cancel", &Decision::Allow), None);
        assert_eq!(
            card_status(&session.items()[0]),
            CardStatus::Request(RequestStatus::Accepted)
        );
        assert_eq!(
            card_status(&session.items()[1]),
            CardStatus::Request(RequestStatus::Cancelled)
        );
    }

    #[test]
    fn turn_cancel_protocol_error_exit_and_resume_failure_all_drain_pending() {
        let events = [
            (AgentEvent::TurnEnd(TurnEnd::Cancelled), Status::Idle),
            (
                AgentEvent::ProtocolError("bad message".into()),
                Status::Exited,
            ),
            (
                AgentEvent::Exited {
                    status: None,
                    stderr_tail: b"diagnostic".to_vec(),
                },
                Status::Exited,
            ),
            (
                AgentEvent::ResumeFailed("missing session".into()),
                Status::ReadOnly,
            ),
        ];
        for (event, status) in events {
            let mut session = Session::new(AgentId::Claude);
            session.begin_turn("Prompt".into(), Vec::new()).unwrap();
            session.apply(permission("first"));
            session.apply(permission("second"));
            let change = session.apply(event);
            assert_eq!(change.updated, [1, 2]);
            assert_eq!(change.appended, 3..4);
            assert!(session.pending.is_empty());
            for row in [1, 2] {
                assert_eq!(
                    card_status(&session.items()[row]),
                    CardStatus::Request(RequestStatus::Cancelled)
                );
            }
            assert_eq!(session.status, status);
            if status == Status::ReadOnly {
                session.apply(AgentEvent::ProtocolError("load failed".into()));
                session.apply(AgentEvent::Exited {
                    status: None,
                    stderr_tail: Vec::new(),
                });
                assert_eq!(session.items().len(), 4);
                assert_eq!(session.status, Status::ReadOnly);
                assert!(session.begin_turn("Retry".into(), Vec::new()).is_none());
            }
        }
    }

    #[test]
    fn transcript_evicts_the_oldest_item_and_preserves_live_row_positions() {
        let mut session = Session::new(AgentId::Claude);
        for index in 0..ITEM_LIMIT {
            session.apply(permission(&index.to_string()));
        }
        let change = session.apply(permission("new"));
        assert_eq!(change.dropped, 1);
        assert_eq!(change.appended, ITEM_LIMIT - 1..ITEM_LIMIT);
        assert_eq!(session.dropped(), 1);
        assert_eq!(session.items().len(), ITEM_LIMIT);
        assert_eq!(session.items()[0].request_id.as_deref(), Some("1"));
        assert_eq!(session.decide("0", &Decision::Allow), None);
        assert_eq!(session.decide("1", &Decision::Allow), Some(0));
    }

    #[test]
    fn archived_rows_exclude_live_tool_output_edit_bodies_and_stderr() {
        let mut session = Session::new(AgentId::Claude);
        session.apply(tool());
        session.apply(AgentEvent::ToolUpdate {
            id: "read".into(),
            status: ToolStatus::Completed,
            detail: Some("SENTINEL-NOT-PERSISTED".into()),
            edit: None,
        });
        session.apply(AgentEvent::WriteRequest {
            request_id: "write".into(),
            edit: ProposedEdit {
                path: "src/lib.rs".into(),
                old_text: Some("old\n".into()),
                new_text: "SENTINEL-NOT-PERSISTED\n".into(),
            },
        });
        session.apply(AgentEvent::Exited {
            status: None,
            stderr_tail: b"SENTINEL-NOT-PERSISTED".to_vec(),
        });
        assert_eq!(
            session.items()[2].detail.as_deref(),
            Some("SENTINEL-NOT-PERSISTED")
        );
        let saved: Vec<_> = session.items().iter().map(Item::saved_content).collect();
        let bytes = serde_json::to_vec(&saved).unwrap();
        assert!(
            !bytes
                .windows(b"SENTINEL-NOT-PERSISTED".len())
                .any(|window| window == b"SENTINEL-NOT-PERSISTED")
        );
        assert!(matches!(
            &saved[1],
            Content::Card {
                diff: Some(EditSummary {
                    added: 1,
                    removed: 1,
                    ..
                }),
                ..
            }
        ));
        assert_eq!(
            saved[2],
            Content::Footer {
                kind: Footer::Exited
            }
        );
    }
}
