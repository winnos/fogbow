//! Document ownership, canonical identity, and the single transaction boundary.
use super::snippet::EditOrigin;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tempest_project::editorconfig::{EditorConfig, IndentSize};
use tempest_project::{DocumentKey, FileState, OpenedFile, SaveError};
use tempest_text::{
    AppliedEdit, AppliedTransaction, Buffer, EditKind, LineEnding, SelectionSet, Transaction,
    UndoGroupToken, UndoHistory,
};

pub type DocumentId = u64;

#[cfg(test)]
thread_local! {
    static TAB_ID_PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
pub enum DocumentEdit<'a> {
    Transaction(&'a Transaction),
    Accept(&'a Transaction, &'a [Option<usize>]),
    Merge(&'a super::merge::ChunkEdit),
    Undo,
    Redo,
    Joined(
        &'a Transaction,
        &'a mut Option<UndoGroupToken>,
        Option<LineEnding>,
    ),
    /// An accept that starts an undo group and returns its token.
    JoinedAccept(
        &'a Transaction,
        &'a [Option<usize>],
        &'a mut Option<UndoGroupToken>,
    ),
    /// A block edit can append to a visible fold header without opening its body.
    Column(&'a Transaction),
    ColumnJoined(&'a Transaction, &'a mut Option<UndoGroupToken>),
    ColumnPadding(&'a Transaction, &'a mut Option<UndoGroupToken>),
    CancelColumnPadding(UndoGroupToken),
    CancelJoined(UndoGroupToken),
}
impl<'a> From<&'a Transaction> for DocumentEdit<'a> {
    fn from(tx: &'a Transaction) -> Self {
        Self::Transaction(tx)
    }
}
pub(crate) struct HistoryEdit {
    pub key: DocumentKey,
    pub shifts: Vec<(std::ops::Range<usize>, std::ops::Range<usize>)>,
    pub buffer: Buffer,
    pub byte: usize,
}
type HistoryEdits = std::rc::Rc<std::cell::RefCell<Vec<HistoryEdit>>>;
pub struct Document {
    history_edits: HistoryEdits,
    pub id: DocumentId,
    pub(crate) last_activation: u64,
    pub path: PathBuf,
    pub file: Option<FileState>,
    canonical: Option<DocumentKey>,
    pub buffer: Option<Buffer>,
    pub selections: SelectionSet,
    pub pairs: super::pairs::Pairs,
    pub viewport: std::rc::Rc<std::cell::RefCell<super::editor::Viewport>>,
    pub folds: super::folds::Folds,
    pub fold_cache: super::folds::FoldCache,
    pub history: UndoHistory,
    pub dirty: bool,
    saved_history_version: u64,
    pub version: u64,
    pub read_only_reason: Option<String>,
    pub error: Option<String>,
    pub mode: super::file_policy::FileMode,
    pub valid_utf8: bool,
    pub syntax: super::syntax::DocumentSyntax,
    pub diagnostics: super::diagnostics::Diagnostics,
    pub find: super::find::Marks,
    pub usages: super::usages::Usages,
    pub completion: super::completion::Completion,
    pub snippet: Option<super::snippet::SnippetSession>,
    pub(crate) lsp_edits: Option<Vec<AppliedTransaction>>,
    pub(crate) bookmark_edits: Option<Vec<AppliedEdit>>,
    pub(crate) editorconfig: Option<EditorConfig>,
    pub changes: super::git_markers::Markers,
    pub view: Option<super::git_view::GitView>,
    pub breakpoints: super::breakpoints::Lines,
    pub(crate) composition_generation: u64,
    pub inlay_hints: super::inlay_hints::Hints,
    pub(crate) views: super::editor_groups::Views,
    pub analysis: super::analysis::Cached,
    pub held: super::diagnostics::Diagnostics,
    pub(crate) typescript_published: Option<u64>,
    pub(crate) typescript_diagnostics_revision: u64,
    pub(crate) code_style: Option<std::sync::Arc<super::code_style::CodeStyle>>,
    pub annotate: super::annotate::AnnotateState,
    pub(crate) web_edits: Option<Vec<AppliedTransaction>>,
    pub(crate) tag_edit: Option<super::html_tags::TagEdit>,
    pub(crate) npm_inlays: super::inlay_hints::Hints,
}
pub struct Indentation {
    pub size: usize,
    pub tab_width: usize,
    pub insert_spaces: bool,
}
impl Document {
    pub fn indentation(&self, settings: &super::settings::Settings) -> Indentation {
        let config = self.editorconfig.as_ref();
        let tab_width = config
            .and_then(|c| c.tab_width)
            .unwrap_or(settings.tab_size) as usize;
        if let Some(style) = &self.code_style {
            let insert_spaces = style.insert_spaces.value;
            return Indentation {
                size: if insert_spaces {
                    style.indent_size.value as usize
                } else {
                    tab_width
                },
                tab_width,
                insert_spaces,
            };
        }
        let insert_spaces = config
            .and_then(|c| c.insert_spaces)
            .unwrap_or(settings.insert_spaces);
        let use_tab_width = !insert_spaces
            && self.valid_utf8
            && self.mode.language_features_enabled()
            && super::test_subject::is_script_path(&self.path);
        Indentation {
            size: match config.and_then(|c| c.indent_size) {
                _ if use_tab_width => tab_width,
                Some(IndentSize::Columns(size)) => size as usize,
                Some(IndentSize::TabWidth) => tab_width,
                None => settings.tab_size as usize,
            },
            tab_width,
            insert_spaces,
        }
    }
    pub fn syntax_snapshot(&self) -> Option<Buffer> {
        self.buffer
            .as_ref()
            .filter(|_| self.mode.language_features_enabled())
            .map(Buffer::snapshot)
    }
    pub fn server_snapshot(&self) -> Option<Buffer> {
        self.buffer
            .as_ref()
            .filter(|_| self.mode.language_features_enabled() && self.valid_utf8)
            .map(Buffer::snapshot)
    }
    pub fn key(&self) -> Option<&DocumentKey> {
        self.canonical.as_ref()
    }
    pub fn name(&self) -> String {
        let name = self
            .path
            .file_name()
            .unwrap_or(self.path.as_os_str())
            .to_string_lossy();
        self.tab_label(&name)
    }
    pub(crate) fn tab_label(&self, label: &str) -> String {
        if let Some(tab) = self.diff()
            && matches!(tab.base, super::git_view::DiffBase::AgentProposal { .. })
        {
            return format!("{} (Diff)", tab.path.display());
        }
        if let Some(revision) = self.diff().and_then(|tab| tab.revision_label.as_deref()) {
            return format!("{label} ({revision})");
        }
        match &self.view {
            Some(super::git_view::GitView::Diff(_)) => format!("{label} (Diff)"),
            Some(super::git_view::GitView::Merge(_)) => format!("{label} (Merge)"),
            Some(super::git_view::GitView::History(_)) => format!("{label} (History)"),
            None => label.to_owned(),
        }
    }
    pub(crate) fn is_diff(&self) -> bool {
        self.diff().is_some()
    }
    pub(crate) fn supports_breakpoints(&self) -> bool {
        self.key().is_some() && self.buffer.is_some() && !self.is_diff()
    }
    pub(crate) fn diff(&self) -> Option<&super::git_view::DiffTab> {
        match &self.view {
            Some(super::git_view::GitView::Diff(tab)) => Some(tab),
            Some(super::git_view::GitView::History(tab)) => Some(&tab.diff),
            _ => None,
        }
    }
    pub(crate) fn diff_mut(&mut self) -> Option<&mut super::git_view::DiffTab> {
        match &mut self.view {
            Some(super::git_view::GitView::Diff(tab)) => Some(tab),
            Some(super::git_view::GitView::History(tab)) => Some(&mut tab.diff),
            _ => None,
        }
    }
    pub fn local_history(&self) -> Option<&super::local_history::HistoryTab> {
        match &self.view {
            Some(super::git_view::GitView::History(tab)) => Some(tab),
            _ => None,
        }
    }
    pub fn local_history_mut(&mut self) -> Option<&mut super::local_history::HistoryTab> {
        match &mut self.view {
            Some(super::git_view::GitView::History(tab)) => Some(tab),
            _ => None,
        }
    }
    pub(crate) fn merge(&self) -> Option<&super::merge::MergeTab> {
        match &self.view {
            Some(super::git_view::GitView::Merge(tab)) => Some(tab),
            _ => None,
        }
    }
    pub(crate) fn merge_mut(&mut self) -> Option<&mut super::merge::MergeTab> {
        match &mut self.view {
            Some(super::git_view::GitView::Merge(tab)) => Some(tab),
            _ => None,
        }
    }
    pub(crate) fn matches_file_path(&self, path: &std::path::Path) -> bool {
        !self.is_diff() && (self.path == path || self.key().is_some_and(|key| key.path() == path))
    }
    /// All text changes, including replay and composition commits, enter here.
    pub fn apply<'a>(
        &mut self,
        edit: impl Into<DocumentEdit<'a>>,
        kind: EditKind,
        now: Duration,
    ) -> Result<Vec<AppliedTransaction>, String> {
        let mut edit = edit.into();
        let replay = matches!(
            edit,
            DocumentEdit::Undo
                | DocumentEdit::Redo
                | DocumentEdit::CancelColumnPadding(_)
                | DocumentEdit::CancelJoined(_)
        );
        let merge = self.merge();
        if merge.is_some_and(|merge| merge.exiting) {
            return Err("The merge result is being refreshed".into());
        }
        if let Some(reason) = &self.read_only_reason
            && !(merge.is_some() && (replay || matches!(edit, DocumentEdit::Merge(_))))
        {
            return Err(reason.clone());
        }
        let buffer = self.buffer.as_mut().ok_or("The file is still loading")?;
        if replay
            || self
                .snippet
                .as_ref()
                .is_some_and(|session| !session.mirror_complete(&self.selections))
        {
            self.snippet = None;
        }
        self.pairs.observe(&self.selections);
        if replay {
            self.pairs.clear();
        }
        let origin = match edit {
            DocumentEdit::Accept(_, participants) => EditOrigin::Accept(participants),
            DocumentEdit::JoinedAccept(_, participants, _) => EditOrigin::Accept(participants),
            _ => EditOrigin::User,
        };
        let before = self.history.version();
        let records = match edit {
            DocumentEdit::Transaction(tx)
            | DocumentEdit::Accept(tx, _)
            | DocumentEdit::Column(tx) => self
                .history
                .apply(tx, buffer, &mut self.selections, kind, now)
                .map(|record| vec![record]),
            DocumentEdit::Merge(choice) => self
                .history
                .apply(&choice.transaction, buffer, &mut self.selections, kind, now)
                .map(|record| vec![record]),
            DocumentEdit::Undo => self.history.undo(buffer, &mut self.selections),
            DocumentEdit::Redo => self.history.redo(buffer, &mut self.selections),
            DocumentEdit::Joined(tx, ref mut group, ending) => self
                .history
                .apply_joined_with_line_ending(**group, tx, buffer, &mut self.selections, ending)
                .map(|(record, token)| {
                    **group = token;
                    vec![record]
                }),
            DocumentEdit::JoinedAccept(tx, _, ref mut group) => self
                .history
                .apply_joined(None, tx, buffer, &mut self.selections)
                .map(|(record, token)| {
                    **group = token;
                    vec![record]
                }),
            DocumentEdit::ColumnJoined(tx, ref mut group) => self
                .history
                .apply_joined(**group, tx, buffer, &mut self.selections)
                .map(|(record, token)| {
                    **group = token;
                    vec![record]
                }),
            DocumentEdit::ColumnPadding(tx, ref mut group) => self
                .history
                .apply_provisional(tx, buffer, &mut self.selections)
                .map(|(record, token)| {
                    **group = token;
                    vec![record]
                }),
            DocumentEdit::CancelColumnPadding(token) => {
                self.history
                    .cancel_joined(token, buffer, &mut self.selections)
            }
            DocumentEdit::CancelJoined(token) => {
                self.history
                    .cancel_joined(token, buffer, &mut self.selections)
            }
        }
        .map_err(|e| e.to_string())?;
        self.pairs.edited(&records);
        let text_changes = records.iter().filter(|r| !r.edits.is_empty()).count();
        let changes = text_changes.max(usize::from(self.history.version() != before));
        if changes != 0 {
            let version = self.history.version();
            if let Some(merge) = self.merge_mut() {
                let choice = match edit {
                    DocumentEdit::Merge(choice) => Some(choice),
                    _ => None,
                };
                merge.edited(&records, version, replay, choice);
            }
            self.dirty = self.merge().is_some() || version != self.saved_history_version;
            self.version += changes as u64;
            self.diagnostics.edited(&records);
            self.held.edited(&records);
            let preserve_headers = matches!(
                edit,
                DocumentEdit::Column(_)
                    | DocumentEdit::ColumnJoined(..)
                    | DocumentEdit::ColumnPadding(..)
                    | DocumentEdit::CancelColumnPadding(_)
            );
            self.folds
                .edited_with_header_policy(&records, preserve_headers);
            self.find.edited(&records);
            self.changes.edited(&records);
            self.breakpoints.edited(&records);
            self.usages.edited(&records, self.version);
            self.completion.edited(&records, self.version);
            self.inlay_hints.edited(&records);
            self.views_edited(&records, preserve_headers);
            self.npm_inlays.edited(&records);
            if self
                .snippet
                .as_mut()
                .is_some_and(|session| !session.edited(&records, origin))
            {
                self.snippet = None;
            }
            if self.snippet.as_ref().is_some_and(|session| {
                !session.mirror_complete(&self.selections)
                    || session.stops.iter().flatten().any(|range| {
                        let buffer = self.buffer.as_ref().unwrap();
                        !super::completion::grapheme_boundary(buffer, range.start)
                            || !super::completion::grapheme_boundary(buffer, range.end)
                    })
            }) {
                self.snippet = None;
            }
            if let Some(key) = self.key() {
                let mut pending = self.history_edits.borrow_mut();
                for (index, record) in records
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| !r.edits.is_empty())
                {
                    pending.push(HistoryEdit {
                        key: key.clone(),
                        shifts: record
                            .edits
                            .iter()
                            .map(|edit| (edit.old_range.clone(), edit.new_range.clone()))
                            .collect(),
                        buffer: records
                            .get(index + 1)
                            .map(|r| r.before.snapshot())
                            .unwrap_or_else(|| self.buffer.as_ref().unwrap().snapshot()),
                        byte: record.selections_after.selections[0].head,
                    });
                }
            }
            for pending in [&mut self.lsp_edits, &mut self.web_edits]
                .into_iter()
                .flatten()
            {
                pending.extend(records.iter().filter(|r| !r.edits.is_empty()).cloned());
                // An ending-only edit still advances the version of the document.
                if text_changes == 0 {
                    pending.extend(records.first().cloned());
                }
            }
            if let Some(pending) = &mut self.bookmark_edits {
                pending.extend(
                    records
                        .iter()
                        .flat_map(|record| record.edits.iter().cloned()),
                );
            }
            if self.mode.language_features_enabled()
                && tempest_syntax::language_for_path(&self.path).is_some()
            {
                self.syntax.edited(&records);
            }
            if self.annotate.on && self.analysis.power_save {
                self.annotate.pause_after_edit();
            } else {
                self.annotate.edited(&records, self.version);
            }
        }
        Ok(records)
    }

    pub(crate) fn apply_joined(
        &mut self,
        transaction: &Transaction,
        mut group: Option<UndoGroupToken>,
        line_ending: Option<LineEnding>,
    ) -> Result<Option<UndoGroupToken>, String> {
        self.apply(
            DocumentEdit::Joined(transaction, &mut group, line_ending),
            EditKind::Isolated,
            Duration::ZERO,
        )?;
        Ok(group)
    }

    pub(crate) fn replace_merge_buffer(&mut self, buffer: Buffer) -> Result<(), String> {
        let old = self.buffer.as_ref().ok_or("The file is still loading")?;
        let tx = Transaction::new(
            vec![tempest_text::Change::new(
                0..old.len_bytes(),
                buffer.to_string(),
            )],
            self.selections.clone(),
            SelectionSet::caret(0),
        );
        let reason = self.read_only_reason.take();
        let result = self.apply(&tx, EditKind::Isolated, Duration::ZERO);
        self.read_only_reason = reason;
        result?;
        self.buffer
            .as_mut()
            .unwrap()
            .set_line_ending(buffer.line_ending());
        self.history = UndoHistory::new(Duration::from_millis(500));
        self.saved_history_version = 0;
        self.dirty = false;
        *self.viewport.borrow_mut() = Default::default();
        Ok(())
    }

    pub(crate) fn finish_merge_reload(&mut self, opened: OpenedFile) -> Result<(), String> {
        let view = self.view.take();
        let mut breakpoints = std::mem::take(&mut self.breakpoints);
        let line_count = opened.buffer.line_count();
        let result = self.replace_merge_buffer(opened.buffer);
        if result.is_ok() {
            breakpoints.clamp(line_count);
        }
        self.breakpoints = breakpoints;
        if let Err(error) = result {
            self.view = view;
            return Err(error);
        }
        self.read_only_reason = opened.disk.read_only_reason().map(str::to_owned);
        self.valid_utf8 = self.read_only_reason.is_none();
        self.mode = super::file_policy::FILE_THRESHOLDS.mode(opened.size_bytes);
        self.file = Some(opened.disk);
        Ok(())
    }
}
#[derive(Clone)]
pub struct OpenRequest {
    pub id: DocumentId,
    pub path: PathBuf,
}
#[derive(Debug, PartialEq, Eq)]
pub enum CloseDecision {
    Closed,
    Ask(DocumentId),
}
pub enum QuitDecision {
    Ready,
    Ask(usize),
}
pub struct SaveBatch {
    pub pending: std::collections::VecDeque<DocumentId>,
    pub purpose: SavePurpose,
}
pub enum SavePurpose {
    KeepOpen,
    CreateStash,
    Quit,
    Close(Vec<DocumentId>),
}
pub enum CloseGroupDecision {
    Close(Vec<DocumentId>),
    Ask {
        targets: Vec<DocumentId>,
        dirty_count: usize,
    },
}
#[derive(Default)]
pub struct Documents {
    pub(crate) bookmark_closes: Vec<super::bookmarks::ClosedDocument>,
    pub(crate) history_edits: HistoryEdits,
    /// Tabs are kept in strictly increasing document-id order for binary lookup.
    pub tabs: Vec<Document>,
    pub active: Option<DocumentId>,
    next: DocumentId,
    activation: u64,
    pub recent: super::recent::Recent,
    pub(crate) breakpoints: super::breakpoints::Breakpoints,
    successful_save_revision: u64,
    pub groups: super::editor_groups::EditorGroups,
}
impl Documents {
    /// The shared precondition for leaving, removing, saving or replacing a document.
    /// Commands use their dispatch policy and the freshest available tree, without I/O.
    pub(crate) fn prepare_document(&mut self, id: DocumentId) {
        if let Some(doc) = self.get_mut(id) {
            doc.drain_pending_accept(Duration::ZERO);
            doc.snippet = None;
            if doc.completion.has_state() {
                doc.completion.close();
            }
        }
        if let Some(doc) = self.get_mut(id)
            && let Some(command) = doc.syntax.take_pending(doc.version, Duration::ZERO, true)
        {
            let context = std::mem::take(&mut doc.syntax.command_context);
            doc.run_syntax_command(
                command,
                &context.settings,
                context.paths.as_ref(),
                context.epoch.elapsed(),
            );
        }
    }

    /// Every activation assignment and tab removal passes this boundary first.
    fn transition(&mut self, active: Option<DocumentId>, remove: Option<DocumentId>) {
        if (active != self.active || remove.is_none())
            && let Some(id) = self.active
        {
            self.prepare_document(id);
        }
        if active != self.active
            && let Some(doc) = self.active.and_then(|id| self.get_mut(id))
        {
            doc.tag_edit = None;
        }
        if let Some(id) = remove {
            self.prepare_document(id);
            if let Some(index) = self.index_of(id) {
                let mut doc = self.tabs.remove(index);
                if let Some(edits) = doc.bookmark_edits.take() {
                    self.bookmark_closes.push(super::bookmarks::ClosedDocument {
                        path: doc.path.clone(),
                        clean: doc
                            .buffer
                            .as_ref()
                            .filter(|_| !doc.dirty)
                            .map(Buffer::snapshot),
                        edits,
                    });
                }
                if let Some(key) = doc.key().filter(|_| doc.supports_breakpoints()) {
                    self.breakpoints
                        .park(key.path().to_owned(), doc.breakpoints);
                }
            }
            debug_assert!(self.tabs.windows(2).all(|pair| pair[0].id < pair[1].id));
        }
        let active = self.groups_transition(active, remove);
        self.active = active;
    }

    pub(crate) fn prepare_all(&mut self) {
        for id in self.tabs.iter().map(|doc| doc.id).collect::<Vec<_>>() {
            self.prepare_document(id);
        }
    }

    /// No filesystem operation happens here; canonicalisation belongs to the reader.
    pub fn request_open(
        &mut self,
        path: PathBuf,
        read_only_reason: Option<String>,
    ) -> Option<OpenRequest> {
        if let Some(doc) = self.tabs.iter_mut().find(|d| d.matches_file_path(&path)) {
            let id = doc.id;
            let retry = doc.buffer.is_none() && doc.error.take().is_some();
            self.switch(id);
            return retry.then_some(OpenRequest { id, path });
        }
        let id = self.push_tab(path.clone(), read_only_reason, None);
        Some(OpenRequest { id, path })
    }
    pub fn open_view(&mut self, path: PathBuf, view: super::git_view::GitView) -> DocumentId {
        if let Some(id) = self.tabs.iter().find_map(|doc| {
            (doc.path == path && doc.view.as_ref().is_some_and(|open| open.same_key(&view)))
                .then_some(doc.id)
        }) {
            self.switch(id);
            return id;
        }
        self.push_tab(path, None, Some(view))
    }
    /// File writability for reverting a revision while the History tab is read-only.
    pub fn history_target_is_writable(&self, id: DocumentId) -> bool {
        let Some(tab) = self.get(id).and_then(Document::local_history) else {
            return false;
        };
        let path = &tab.diff.path;
        match self.tabs.iter().find(|doc| doc.matches_file_path(path)) {
            Some(doc) => {
                doc.view.is_none() && doc.buffer.is_some() && doc.read_only_reason.is_none()
            }
            None => std::fs::symlink_metadata(path)
                .is_ok_and(|metadata| metadata.is_file() && !metadata.permissions().readonly()),
        }
    }
    fn push_tab(
        &mut self,
        path: PathBuf,
        read_only_reason: Option<String>,
        view: Option<super::git_view::GitView>,
    ) -> DocumentId {
        self.next += 1;
        let id = self.next;
        self.tabs.push(Document {
            history_edits: self.history_edits.clone(),
            id,
            last_activation: 0,
            path,
            file: None,
            canonical: None,
            buffer: None,
            selections: SelectionSet::default(),
            pairs: Default::default(),
            viewport: Default::default(),
            folds: Default::default(),
            fold_cache: Default::default(),
            history: UndoHistory::new(Duration::from_millis(500)),
            dirty: false,
            saved_history_version: 0,
            version: 0,
            read_only_reason,
            error: None,
            mode: Default::default(),
            valid_utf8: false,
            syntax: Default::default(),
            diagnostics: Default::default(),
            find: Default::default(),
            usages: Default::default(),
            completion: Default::default(),
            snippet: None,
            lsp_edits: None,
            bookmark_edits: None,
            editorconfig: None,
            changes: Default::default(),
            view,
            breakpoints: Default::default(),
            composition_generation: 0,
            inlay_hints: Default::default(),
            views: super::editor_groups::Views::new(self.groups.focused()),
            analysis: Default::default(),
            held: Default::default(),
            typescript_published: None,
            typescript_diagnostics_revision: 0,
            code_style: None,
            annotate: Default::default(),
            web_edits: None,
            tag_edit: None,
            npm_inlays: Default::default(),
        });
        debug_assert!(self.tabs.windows(2).all(|pair| pair[0].id < pair[1].id));
        self.switch(id);
        id
    }
    pub fn complete_open(&mut self, id: DocumentId, result: Result<OpenedFile, String>) {
        let Some(index) = self.tabs.iter().position(|d| d.id == id) else {
            return;
        };
        if self.tabs[index].is_diff() || self.tabs[index].buffer.is_some() {
            return;
        }
        match result {
            Ok(opened) => {
                if let Some(existing) = self
                    .tabs
                    .iter()
                    .find(|d| d.id != id && d.key() == Some(opened.disk.key()))
                    .map(|d| d.id)
                {
                    let activation = self.tabs[index].last_activation;
                    let active = if self.active == Some(id) {
                        Some(existing)
                    } else {
                        self.active
                    };
                    self.redirect_group_tabs(id, existing);
                    self.transition(active, Some(id));
                    let doc = self.get_mut(existing).unwrap();
                    doc.last_activation = doc.last_activation.max(activation);
                    let activation = doc.last_activation;
                    self.recent.record(opened.disk.key().clone(), activation);
                    return;
                }
                let doc = &mut self.tabs[index];
                doc.path = opened.disk.key().path().to_owned();
                if doc.read_only_reason.is_none() {
                    doc.read_only_reason = opened.disk.read_only_reason().map(str::to_owned);
                }
                doc.canonical = Some(opened.disk.key().clone());
                doc.valid_utf8 = opened.disk.read_only_reason().is_none();
                doc.file = Some(opened.disk);
                doc.mode = super::file_policy::FILE_THRESHOLDS.mode(opened.size_bytes);
                doc.breakpoints = self.breakpoints.adopt(&doc.path);
                doc.breakpoints.clamp(opened.buffer.line_count());
                doc.buffer = Some(opened.buffer);
                self.recent
                    .record(doc.canonical.as_ref().unwrap().clone(), doc.last_activation);
            }
            Err(error) => self.tabs[index].error = Some(error),
        }
    }
    pub(crate) fn complete_configured_open(
        &mut self,
        id: DocumentId,
        result: Result<(OpenedFile, EditorConfig), String>,
    ) {
        match result {
            Ok((opened, config)) => {
                let key = opened.disk.key().clone();
                self.complete_open(id, Ok(opened));
                self.configure_open(&key, config);
            }
            Err(error) => self.complete_open(id, Err(error)),
        }
    }
    pub(crate) fn configure_open(&mut self, key: &DocumentKey, config: EditorConfig) {
        if let Some(doc) = self.tabs.iter_mut().find(|doc| doc.key() == Some(key))
            && doc.editorconfig.is_none()
        {
            doc.editorconfig = Some(config);
        }
    }
    fn index_of(&self, id: DocumentId) -> Option<usize> {
        let tab_id = |tab: &Document| {
            #[cfg(test)]
            TAB_ID_PROBES.set(TAB_ID_PROBES.get() + 1);
            tab.id
        };
        let index = self.tabs.binary_search_by_key(&id, tab_id).ok();
        debug_assert!(index.is_some() || self.tabs.iter().all(|tab| tab.id != id));
        index
    }
    pub fn get(&self, id: DocumentId) -> Option<&Document> {
        self.index_of(id).map(|index| &self.tabs[index])
    }
    pub fn get_mut(&mut self, id: DocumentId) -> Option<&mut Document> {
        self.index_of(id).map(|index| &mut self.tabs[index])
    }
    pub fn active(&self) -> Option<&Document> {
        self.get(self.active?)
    }
    pub fn switch(&mut self, id: DocumentId) {
        if self.get(id).is_some() {
            self.transition(Some(id), None);
            self.record_activation(id);
        }
    }
    fn record_activation(&mut self, id: DocumentId) {
        self.activation += 1;
        let activation = self.activation;
        let doc = self.get_mut(id).unwrap();
        doc.last_activation = activation;
        if !doc.is_diff()
            && let Some(key) = doc.key().cloned()
        {
            self.recent.record(key, activation);
        }
    }
    pub fn dirty_ids(&mut self) -> Vec<DocumentId> {
        self.prepare_all();
        self.tabs
            .iter()
            .filter(|doc| !doc.is_diff() && doc.dirty)
            .map(|doc| doc.id)
            .collect()
    }
    pub fn request_quit(&mut self) -> QuitDecision {
        self.prepare_all();
        let count = self.tabs.iter().filter(|doc| doc.dirty).count();
        if count == 0 {
            QuitDecision::Ready
        } else {
            QuitDecision::Ask(count)
        }
    }
    pub fn close_targets(&self, keep: Option<DocumentId>) -> Vec<DocumentId> {
        self.tabs
            .iter()
            .filter(|doc| Some(doc.id) != keep)
            .map(|doc| doc.id)
            .collect()
    }
    pub fn request_close_group(&mut self, targets: Vec<DocumentId>) -> CloseGroupDecision {
        for id in &targets {
            self.prepare_document(*id);
        }
        let dirty_count = targets
            .iter()
            .filter(|id| self.get(**id).is_some_and(|doc| doc.dirty))
            .count();
        if dirty_count == 0 {
            CloseGroupDecision::Close(targets)
        } else {
            CloseGroupDecision::Ask {
                targets,
                dirty_count,
            }
        }
    }
    pub fn request_close(&mut self, id: DocumentId) -> CloseDecision {
        self.prepare_document(id);
        if self.get(id).is_some_and(|d| d.dirty) {
            CloseDecision::Ask(id)
        } else {
            self.close(id);
            CloseDecision::Closed
        }
    }
    pub fn close(&mut self, id: DocumentId) {
        if let Some(index) = self.tabs.iter().position(|d| d.id == id) {
            let active = if self.active == Some(id) {
                self.tabs
                    .get(index + 1)
                    .or_else(|| index.checked_sub(1).and_then(|i| self.tabs.get(i)))
                    .map(|doc| doc.id)
            } else {
                self.active
            };
            let was_active = self.active == Some(id);
            self.transition(active, Some(id));
            if was_active && let Some(active) = self.active {
                self.record_activation(active);
            }
        }
    }
    pub fn description(&self, id: DocumentId, root: &Path) -> Option<String> {
        let doc = self.get(id)?;
        if self
            .tabs
            .iter()
            .filter(|d| d.path.file_name() == doc.path.file_name())
            .count()
            < 2
        {
            return None;
        }
        Some(
            doc.path
                .parent()?
                .strip_prefix(root)
                .unwrap_or(doc.path.parent()?)
                .to_string_lossy()
                .into_owned(),
        )
    }
    /// The disk reader supplies text; apply it through the same edit boundary as typing.
    pub fn complete_reload(
        &mut self,
        id: DocumentId,
        version: u64,
        opened: OpenedFile,
    ) -> Result<(), String> {
        self.prepare_document(id);
        let doc = self.get_mut(id).ok_or("The document was closed")?;
        if doc.is_diff() {
            return Ok(());
        }
        if doc.version != version {
            return Err("The document changed while reloading".into());
        }
        if let Some(reason) = opened.disk.read_only_reason() {
            return Err(reason.to_owned());
        }
        let buffer = doc.buffer.as_ref().ok_or("The file is still loading")?;
        let tx = Transaction::new(
            vec![tempest_text::Change::new(
                0..buffer.len_bytes(),
                opened.buffer.to_string(),
            )],
            doc.selections.clone(),
            SelectionSet::caret(0),
        );
        doc.history.break_group();
        let mut breakpoints = std::mem::take(&mut doc.breakpoints);
        let result = doc.apply(&tx, EditKind::Isolated, Duration::ZERO);
        if result.is_ok() {
            breakpoints.clamp(opened.buffer.line_count());
        }
        doc.breakpoints = breakpoints;
        result?;
        if let Some(edits) = &mut doc.bookmark_edits {
            // Reload rebuilds bookmark anchors from disk text.
            edits.clear();
        }
        doc.buffer
            .as_mut()
            .unwrap()
            .set_line_ending(opened.buffer.line_ending());
        doc.file = Some(opened.disk);
        doc.saved_history_version = doc.history.version();
        doc.dirty = false;
        *doc.viewport.borrow_mut() = Default::default();
        Ok(())
    }

    /// Counts writes even when the saved history version stays the same or the tab closes.
    pub(crate) fn successful_save_revision(&self) -> u64 {
        self.successful_save_revision
    }

    pub fn complete_save(
        &mut self,
        id: DocumentId,
        history_version: u64,
        result: Result<FileState, (FileState, SaveError)>,
    ) -> Result<bool, SaveError> {
        let Some(doc) = self.get_mut(id) else {
            return Ok(false);
        };
        match result {
            Ok(disk) => {
                doc.file = Some(disk);
                doc.saved_history_version = history_version;
                doc.dirty = doc.history.version() != history_version;
                let clean = !doc.dirty;
                doc.annotate.saves += 1;
                self.successful_save_revision += 1;
                Ok(clean)
            }
            Err((disk, error)) => {
                doc.file = Some(disk);
                Err(error)
            }
        }
    }
}

impl Documents {
    pub fn retarget(&mut self, id: DocumentId, disk: FileState) -> Option<DocumentKey> {
        if self
            .tabs
            .iter()
            .any(|doc| doc.id != id && doc.key() == Some(disk.key()))
        {
            return None;
        }
        let doc = self.get_mut(id)?;
        doc.buffer.as_ref()?;
        doc.file.as_ref()?;
        let key = disk.key().clone();
        doc.path = key.path().to_owned();
        doc.file = Some(disk);
        doc.canonical.replace(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempest_text::{Change, SelectionSet};

    #[test]
    fn undo_shifts_the_marks_back() {
        let mut documents = Documents::default();
        let id = documents.request_open("marks.txt".into(), None).unwrap().id;
        let doc = documents.get_mut(id).unwrap();
        doc.buffer = Some(Buffer::new("a a"));
        let query = tempest_text::SearchQuery::new("a", Default::default())
            .unwrap()
            .unwrap();
        doc.find.anchor = 2;
        doc.find.publish(
            super::super::find::Key {
                document: id,
                version: doc.version,
                query: "a".into(),
                options: Default::default(),
                scope: vec![0..3],
            },
            query
                .find(
                    doc.buffer.as_ref().unwrap(),
                    &[],
                    super::super::find::Marks::LIMIT,
                    &|| false,
                )
                .unwrap(),
        );
        doc.apply(
            &Transaction::new(
                vec![Change::new(0..0, "xx")],
                SelectionSet::caret(0),
                SelectionSet::caret(2),
            ),
            EditKind::Isolated,
            Duration::ZERO,
        )
        .unwrap();
        assert_eq!(*doc.find.ranges, [2..3, 4..5]);
        assert_eq!(doc.find.current, Some(4..5));
        assert_eq!(doc.find.anchor, 4);
        assert_eq!(doc.find.scope, [0..5]);
        doc.apply(DocumentEdit::Undo, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        assert_eq!(*doc.find.ranges, [0..1, 2..3]);
        assert_eq!(doc.find.current, Some(2..3));
        assert_eq!(doc.find.anchor, 2);
        assert_eq!(doc.find.scope, [0..3]);
        doc.apply(DocumentEdit::Redo, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        assert_eq!(*doc.find.ranges, [2..3, 4..5]);
    }

    #[test]
    fn tabs_stay_sorted_by_id_through_open_and_close() {
        let mut docs = Documents::default();
        let mut opened = Vec::new();
        let mut seed = 0x0375_105b_abe1_aabb_u64;
        for step in 0..1_000 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let draw = (seed >> 32) as usize;
            if opened.is_empty() || !draw.is_multiple_of(3) {
                let path = PathBuf::from(format!("tab-{step}.ts"));
                opened.push(docs.request_open(path, None).unwrap().id);
            } else {
                let index = (draw / 3) % opened.len();
                docs.close(opened.remove(index));
            }
            assert_eq!(
                docs.tabs.iter().map(|tab| tab.id).collect::<Vec<_>>(),
                opened,
                "tab order after step {step}"
            );
        }
    }

    #[test]
    fn lookups_find_present_ids_and_miss_absent_ids_after_removals() {
        let mut docs = Documents::default();
        let [first, middle, last] = ["first.ts", "middle.ts", "last.ts"]
            .map(|file| docs.request_open(file.into(), None).unwrap().id);
        docs.switch(middle);
        assert_eq!(docs.active().unwrap().id, middle);
        docs.close(middle);
        assert!(docs.get(middle).is_none());
        assert!(docs.get_mut(middle).is_none());
        assert_eq!(docs.get(first).unwrap().id, first);
        docs.get_mut(last).unwrap().error = Some("last tab".into());
        assert_eq!(docs.active().unwrap().id, last);
        assert_eq!(docs.active().unwrap().error.as_deref(), Some("last tab"));

        docs.close(last);
        assert_eq!(docs.active().unwrap().id, first);
        assert!(docs.get(last).is_none());
        assert!(docs.get_mut(last).is_none());
        docs.close(first);
        assert!(docs.active().is_none());
        assert!(docs.get(first).is_none());
        assert!(docs.get_mut(first).is_none());
    }

    #[test]
    fn lookup_by_id_probes_logarithmically() {
        let mut docs = Documents::default();
        for index in 0..1_024 {
            docs.request_open(format!("tab-{index}.ts").into(), None)
                .unwrap();
        }
        let last = docs.active.unwrap();
        TAB_ID_PROBES.set(0);
        assert_eq!(docs.get(last).unwrap().id, last);
        let probes = TAB_ID_PROBES.get();
        println!("tab id lookup: {} tabs, {probes} probes", docs.tabs.len());
        assert!(
            (1..=11).contains(&probes),
            "expected at most 11 probes, got {probes}"
        );
    }

    fn open(docs: &mut Documents, path: &Path) -> DocumentId {
        let req = docs.request_open(path.into(), None).unwrap();
        docs.complete_open(
            req.id,
            tempest_project::open_file(path).map_err(|e| e.to_string()),
        );
        req.id
    }
    fn edit(doc: &mut Document) -> Result<Vec<AppliedTransaction>, String> {
        doc.apply(
            &Transaction::new(
                vec![Change::new(0..0, "x")],
                SelectionSet::caret(0),
                SelectionSet::caret(1),
            ),
            EditKind::Isolated,
            Duration::ZERO,
        )
    }
    #[test]
    fn lifecycle_boundaries_run_pending_edits_before_classification_or_departure() {
        use super::super::{actions::ActionId, syntax::PendingCommand};
        for boundary in [
            "switch",
            "open",
            "navigation",
            "close",
            "close_group",
            "quit",
            "save_batch",
            "reload",
        ] {
            let temp = tempfile::tempdir().unwrap();
            let first = temp.path().join("first.ts");
            let second = temp.path().join("second.ts");
            std::fs::write(&first, "f(a);").unwrap();
            std::fs::write(&second, "g(b);").unwrap();
            let mut docs = Documents::default();
            let id = open(&mut docs, &first);
            let other = open(&mut docs, &second);
            docs.switch(id);
            docs.get_mut(id).unwrap().syntax.pending_command = Some(PendingCommand {
                id: ActionId::ToggleComment.try_into().unwrap(),
                version: 0,
                deadline: Duration::MAX,
            });
            match boundary {
                "switch" => docs.switch(other),
                "open" => {
                    docs.request_open(second.clone(), None);
                }
                "navigation" => {
                    let key = docs.get(other).unwrap().key().unwrap().clone();
                    assert_eq!(docs.activate_navigation(&key, None), Some(other));
                }
                "close" => assert_eq!(docs.request_close(id), CloseDecision::Ask(id)),
                "close_group" => assert!(matches!(
                    docs.request_close_group(vec![id]),
                    CloseGroupDecision::Ask { dirty_count: 1, .. }
                )),
                "quit" => assert!(matches!(docs.request_quit(), QuitDecision::Ask(1))),
                "save_batch" => assert_eq!(docs.dirty_ids(), [id]),
                "reload" => assert!(
                    docs.complete_reload(id, 0, tempest_project::open_file(&first).unwrap())
                        .is_err()
                ),
                _ => unreachable!(),
            }
            let doc = docs.get(id).unwrap();
            assert_eq!(
                doc.buffer.as_ref().unwrap().serialize(),
                "// f(a);",
                "{boundary}"
            );
            assert!(doc.syntax.pending_command.is_none(), "{boundary}");
            let doc = docs.get_mut(id).unwrap();
            doc.apply(DocumentEdit::Undo, EditKind::Isolated, Duration::ZERO)
                .unwrap();
            assert_eq!(
                doc.buffer.as_ref().unwrap().serialize(),
                "f(a);",
                "{boundary}: undo"
            );
        }
    }

    #[test]
    fn removal_runs_pending_edit_even_when_explicitly_discarding_the_document() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("a.ts");
        std::fs::write(&path, "f(a);").unwrap();
        let mut docs = Documents::default();
        let id = open(&mut docs, &path);
        docs.get_mut(id).unwrap().syntax.pending_command =
            Some(super::super::syntax::PendingCommand {
                id: super::super::actions::ActionId::ToggleComment
                    .try_into()
                    .unwrap(),
                version: 0,
                deadline: Duration::MAX,
            });
        docs.close(id);
        assert!(docs.tabs.is_empty());
        assert!(docs.active.is_none());
        let edits = docs.history_edits.borrow();
        assert_eq!(edits.len(), 1, "removal dropped the queued edit");
        assert_eq!(edits[0].buffer.serialize(), "// f(a);");
    }

    #[test]
    fn group_close_targets_and_decision_count_only_the_requested_dirty_documents() {
        let temp = tempfile::tempdir().unwrap();
        let mut docs = Documents::default();
        for name in ["a.ts", "b.ts", "c.ts"] {
            let path = temp.path().join(name);
            std::fs::write(&path, name).unwrap();
            open(&mut docs, &path);
        }
        edit(docs.get_mut(1).unwrap()).unwrap();
        edit(docs.get_mut(3).unwrap()).unwrap();
        assert_eq!(docs.active, Some(3));
        let targets = docs.close_targets(Some(1));
        assert_eq!(targets, [2, 3]);
        match docs.request_close_group(targets) {
            CloseGroupDecision::Ask {
                targets,
                dirty_count,
            } => {
                assert_eq!(targets, [2, 3]);
                assert_eq!(dirty_count, 1);
            }
            _ => panic!("dirty group must ask before closing anything"),
        }
        assert_eq!(docs.tabs.len(), 3);
        assert_eq!(docs.active, Some(3));
        assert_eq!(docs.close_targets(None), [1, 2, 3]);
        assert!(
            matches!(docs.request_close_group(vec![2]), CloseGroupDecision::Close(ids) if ids == [2])
        );
    }
    #[test]
    fn stale_or_read_only_reload_cannot_replace_document_text() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("a.ts");
        std::fs::write(&path, "original").unwrap();
        let mut docs = Documents::default();
        let id = open(&mut docs, &path);
        edit(docs.get_mut(id).unwrap()).unwrap();
        std::fs::write(&path, "disk").unwrap();
        assert!(
            docs.complete_reload(id, 0, tempest_project::open_file(&path).unwrap())
                .is_err()
        );
        assert_eq!(
            docs.get(id).unwrap().buffer.as_ref().unwrap().to_string(),
            "xoriginal"
        );
        let doc = docs.get_mut(id).unwrap();
        doc.read_only_reason = Some("Read-only target".into());
        assert!(
            docs.complete_reload(id, 1, tempest_project::open_file(&path).unwrap())
                .is_err()
        );
        let doc = docs.get(id).unwrap();
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), "xoriginal");
        assert!(doc.dirty);
        assert_eq!(doc.version, 1);
    }
    #[test]
    fn tree_opened_tab_stays_editable_after_a_jump_to_it() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("node_modules/pkg/index.d.ts");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "declare const n: number;").unwrap();
        let mut docs = Documents::default();
        let id = open(&mut docs, &path);
        let canonical = docs.get(id).unwrap().path.clone();
        assert!(
            docs.request_open(canonical, Some("Definition in node_modules".into()))
                .is_none()
        );
        assert!(docs.get(id).unwrap().read_only_reason.is_none());
        assert!(edit(docs.get_mut(id).unwrap()).is_ok());
    }
    #[test]
    fn canonical_duplicate_preserves_the_existing_tabs_access_policy() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("a.ts");
        let alias = temp.path().join("alias.ts");
        std::fs::write(&path, "n").unwrap();
        std::os::unix::fs::symlink(&path, &alias).unwrap();
        let mut docs = Documents::default();
        let id = open(&mut docs, &path);
        let request = docs
            .request_open(alias.clone(), Some("Definition target".into()))
            .unwrap();
        docs.complete_open(
            request.id,
            tempest_project::open_file(alias).map_err(|e| e.to_string()),
        );
        assert_eq!(docs.active, Some(id));
        assert_eq!(docs.tabs.len(), 1);
        assert!(docs.get(id).unwrap().read_only_reason.is_none());
    }
    #[test]
    fn undo_to_saved_history_clears_dirty_and_redo_restores_it() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("a.ts");
        std::fs::write(&path, "original").unwrap();
        let mut docs = Documents::default();
        let id = open(&mut docs, &path);
        let doc = docs.get_mut(id).unwrap();
        edit(doc).unwrap();
        assert!(doc.dirty);
        doc.apply(DocumentEdit::Undo, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        assert_eq!(doc.buffer.as_ref().unwrap().serialize(), "original");
        assert!(!doc.dirty);
        doc.apply(DocumentEdit::Redo, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        assert!(doc.dirty);
    }
    #[test]
    fn saved_history_survives_async_edits_redo_and_a_new_branch() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("a.ts");
        std::fs::write(&path, "original").unwrap();
        let mut docs = Documents::default();
        let id = open(&mut docs, &path);
        let doc = docs.get_mut(id).unwrap();
        edit(doc).unwrap();
        let saved = doc.history.version();
        doc.history.break_group();
        let mut disk = doc.file.take().unwrap();
        disk.save(doc.buffer.as_ref().unwrap(), false).unwrap();
        doc.selections = SelectionSet::caret(0);
        edit(doc).unwrap();
        assert!(!docs.complete_save(id, saved, Ok(disk)).unwrap());
        let doc = docs.get_mut(id).unwrap();
        doc.apply(DocumentEdit::Undo, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        assert!(!doc.dirty);
        assert_eq!(doc.buffer.as_ref().unwrap().serialize(), "xoriginal");
        doc.apply(DocumentEdit::Redo, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        assert!(doc.dirty);
        doc.apply(DocumentEdit::Undo, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        doc.apply(DocumentEdit::Undo, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        assert!(doc.dirty);
        edit(doc).unwrap();
        assert!(
            doc.dirty,
            "a new branch must not reuse the saved history identity"
        );
        assert!(!doc.history.can_redo());
    }
    #[test]
    fn large_file_flag_refuses_parse_and_attach_requests() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("large.js");
        std::fs::File::create(&path)
            .unwrap()
            .set_len(super::super::file_policy::FILE_THRESHOLDS.large_file_bytes + 1)
            .unwrap();
        let mut docs = Documents::default();
        let id = open(&mut docs, &path);
        let doc = docs.get_mut(id).unwrap();
        assert!(doc.syntax_snapshot().is_none());
        assert!(doc.server_snapshot().is_none());
        assert!(
            doc.read_only_reason.is_none(),
            "large files remain editable"
        );
        let len = doc.buffer.as_ref().unwrap().len_bytes();
        doc.apply(
            &Transaction::new(
                vec![Change::new(0..len, "small now")],
                SelectionSet::caret(0),
                SelectionSet::caret(9),
            ),
            EditKind::Isolated,
            Duration::ZERO,
        )
        .unwrap();
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), "small now");
        assert!(doc.dirty);
        assert!(
            !doc.mode.language_features_enabled(),
            "mode is an open-time decision"
        );
        assert!(doc.syntax_snapshot().is_none());
        assert!(doc.server_snapshot().is_none());
        doc.file
            .as_mut()
            .unwrap()
            .save(doc.buffer.as_ref().unwrap(), false)
            .unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "small now");
        let path = temp.path().join("normal.ts");
        std::fs::write(&path, "const a = 1;").unwrap();
        let normal = open(&mut docs, &path);
        assert!(docs.get(normal).unwrap().syntax_snapshot().is_some());
        assert!(docs.get(normal).unwrap().server_snapshot().is_some());
        let disk = docs.get_mut(normal).unwrap().file.take();
        assert!(
            docs.get(normal).unwrap().server_snapshot().is_some(),
            "a pending save can own the disk state"
        );
        docs.get_mut(normal).unwrap().file = disk;
        let readonly_path = temp.path().join("readonly.ts");
        std::fs::write(&readonly_path, "const n = 1;").unwrap();
        let readonly = docs
            .request_open(
                readonly_path.clone(),
                Some("Read-only definition target".into()),
            )
            .unwrap()
            .id;
        docs.complete_open(
            readonly,
            tempest_project::open_file(readonly_path).map_err(|error| error.to_string()),
        );
        assert!(docs.get(readonly).unwrap().read_only_reason.is_some());
        assert!(
            docs.get(readonly).unwrap().server_snapshot().is_some(),
            "valid read-only documents can use language services"
        );
        let invalid = temp.path().join("invalid.ts");
        std::fs::write(&invalid, [255]).unwrap();
        let invalid = open(&mut docs, &invalid);
        assert!(docs.get(invalid).unwrap().server_snapshot().is_none());
    }
    #[test]
    fn opening_same_canonical_path_twice_returns_same_document() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("a.ts");
        std::fs::write(&path, "a").unwrap();
        let alias = temp.path().join("alias.ts");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&path, &alias).unwrap();
        let mut docs = Documents::default();
        let id = open(&mut docs, &path);
        let second = open(&mut docs, &alias);
        assert_ne!(id, second);
        assert_eq!(docs.tabs.len(), 1);
        assert_eq!(docs.active, Some(id));
    }
    #[test]
    fn apply_transaction_is_rejected_on_read_only_document() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("bad.ts");
        std::fs::write(&path, [255]).unwrap();
        let mut docs = Documents::default();
        let id = open(&mut docs, &path);
        let doc = docs.get_mut(id).unwrap();
        let before = doc.buffer.as_ref().unwrap().serialize();
        assert!(edit(doc).is_err());
        assert_eq!(doc.buffer.as_ref().unwrap().serialize(), before);
        assert!(!doc.dirty);
    }
    #[test]
    fn closing_dirty_document_requires_a_decision() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("a.ts");
        std::fs::write(&path, "a").unwrap();
        let mut docs = Documents::default();
        let id = open(&mut docs, &path);
        edit(docs.get_mut(id).unwrap()).unwrap();
        assert_eq!(docs.request_close(id), CloseDecision::Ask(id));
        assert!(docs.get(id).is_some());
        docs.close(id);
        assert!(docs.tabs.is_empty());
    }
    #[test]
    fn failed_or_conflicting_save_keeps_document_open_and_dirty() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("a.ts");
        std::fs::write(&path, "a").unwrap();
        let mut docs = Documents::default();
        let id = open(&mut docs, &path);
        edit(docs.get_mut(id).unwrap()).unwrap();
        let doc = docs.get_mut(id).unwrap();
        let mut disk = doc.file.take().unwrap();
        std::fs::remove_file(&path).unwrap();
        let error = disk.save(doc.buffer.as_ref().unwrap(), false).unwrap_err();
        let version = doc.version;
        assert!(docs.complete_save(id, version, Err((disk, error))).is_err());
        assert!(docs.get(id).unwrap().dirty);
        assert_eq!(docs.active, Some(id));
        let doc = docs.get_mut(id).unwrap();
        let mut disk = doc.file.take().unwrap();
        let version = doc.version;
        std::fs::create_dir(&path).unwrap();
        let error = disk.save(doc.buffer.as_ref().unwrap(), true).unwrap_err();
        assert!(matches!(error, SaveError::Io(_)));
        assert!(docs.complete_save(id, version, Err((disk, error))).is_err());
        assert!(docs.get(id).unwrap().dirty);
    }
    #[test]
    fn tab_description_appears_only_for_same_named_open_files() {
        let mut docs = Documents::default();
        let root = Path::new("/repo");
        let first = docs.request_open(root.join("one/a.ts"), None).unwrap().id;
        assert!(docs.description(first, root).is_none());
        docs.request_open(root.join("two/a.ts"), None);
        assert_eq!(docs.description(first, root).as_deref(), Some("one"));
    }
    #[test]
    fn open_request_returns_before_the_file_is_read() {
        let mut docs = Documents::default();
        let path = PathBuf::from("/a path that cannot exist/file.ts");
        let req = docs.request_open(path.clone(), None).unwrap();
        assert_eq!(req.path, path);
        assert!(docs.get(req.id).unwrap().buffer.is_none());
        assert_eq!(docs.active, Some(req.id));
        docs.close(req.id);
        docs.complete_open(req.id, Err("late failure".into()));
        assert!(docs.tabs.is_empty());
    }
    #[test]
    fn document_apply_returns_replay_records_and_guards_read_only_history() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("a.ts");
        std::fs::write(&path, "original").unwrap();
        let mut docs = Documents::default();
        let id = open(&mut docs, &path);
        let doc = docs.get_mut(id).unwrap();
        edit(doc).unwrap();
        let records = doc
            .apply(DocumentEdit::Undo, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].edits[0].deleted_text, "x");
        assert_eq!(doc.version, 2);
        doc.read_only_reason = Some("Definition target".into());
        assert!(
            doc.apply(DocumentEdit::Redo, EditKind::Isolated, Duration::ZERO)
                .is_err()
        );
        assert_eq!(doc.buffer.as_ref().unwrap().serialize(), "original");
        assert_eq!(doc.version, 2);
        doc.read_only_reason = None;
        doc.apply(DocumentEdit::Redo, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        assert_eq!(doc.buffer.as_ref().unwrap().serialize(), "xoriginal");
        doc.read_only_reason = Some("Definition target".into());
        assert!(
            doc.apply(DocumentEdit::Undo, EditKind::Isolated, Duration::ZERO)
                .is_err()
        );
        assert_eq!(doc.buffer.as_ref().unwrap().serialize(), "xoriginal");
        assert_eq!(doc.version, 3);
    }

    #[test]
    fn an_edit_shifts_the_documents_inlay_hints() {
        let mut documents = Documents::default();
        let id = documents.request_open("hints.ts".into(), None).unwrap().id;
        let doc = documents.get_mut(id).unwrap();
        doc.buffer = Some(Buffer::new("fn(1)"));
        doc.inlay_hints.replace(
            0..5,
            vec![super::super::lsp::InlayHint {
                byte: 3,
                label: "arg:".into(),
                kind: tempest_lsp::inlay_hints::Kind::Parameter,
                padding_left: false,
                padding_right: true,
            }],
        );
        doc.apply(
            &Transaction::new(
                vec![Change::new(0..0, "  ")],
                SelectionSet::caret(0),
                SelectionSet::caret(2),
            ),
            EditKind::Isolated,
            Duration::ZERO,
        )
        .unwrap();
        let snapshot = doc.inlay_hints.snapshot();
        assert!(snapshot.on_row(3..=3).is_empty());
        assert_eq!(snapshot.on_row(5..=5).len(), 1);
        assert_eq!(doc.inlay_hints.covered(), Some(0..7));
    }
}

#[cfg(test)]
mod retry_tests {
    use super::*;
    #[test]
    fn reopening_a_failed_tab_retries_the_read_in_place() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("later.ts");
        let mut docs = Documents::default();
        let first = docs.request_open(path.clone(), None).unwrap();
        docs.complete_open(first.id, Err("file unavailable".into()));
        std::fs::write(&path, "now available").unwrap();
        let retry = docs
            .request_open(path.clone(), None)
            .expect("retry must request a new read");
        assert_eq!(retry.id, first.id);
        assert!(docs.active().unwrap().error.is_none());
        assert!(
            docs.request_open(path.clone(), None).is_none(),
            "coalesce pending reads"
        );
        docs.complete_open(retry.id, Ok(tempest_project::open_file(&path).unwrap()));
        assert_eq!(docs.tabs.len(), 1);
        assert_eq!(
            docs.active().unwrap().buffer.as_ref().unwrap().to_string(),
            "now available"
        );
        assert!(docs.active().unwrap().error.is_none());
    }
}
