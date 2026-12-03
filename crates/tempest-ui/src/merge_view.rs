//! The editor owns the result and its undo history. Git writes use the session queue.
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};

use gpui::{
    Context, Div, InteractiveElement as _, ParentElement as _, Pixels, ScrollEvent, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, prelude::FluentBuilder as _,
    relative,
};
use tempest_git::{Entry, GitError, Region, ThreeWay};
use tempest_project::OpenedFile;
use tempest_text::{Buffer, EditKind, LineEnding};

use crate::{
    actions,
    diff_view::{RowStyle, diff_button},
    foundation::Foundation,
    local_history_vcs::expect_git_write,
    state::{
        actions::{ActionContext, ActionId},
        dialog::{Button, Choice, Dialog},
        documents::{Document, DocumentEdit, DocumentId},
        git::Repo,
        git_view::GitView,
        merge::{Choice as ChunkChoice, MergeTab, PaneSide},
    },
    theme_adapter::{ThemeAdapter, color, length},
};

const STALE: &str = "The conflict changed outside Tempest — reopen the file";
const TEXT_ONLY: &str = "No conflict markers remain on disk. Opened as text.";
const TERMINAL: &str = "Resolve this conflict in the terminal";
pub(crate) const MERGE_SAVE_NOTICE: &str = "Use Mark Resolved or Edit as Text";

#[derive(Default)]
pub(crate) struct Host {
    opening: HashSet<DocumentId>,
    text_only: HashMap<DocumentId, Entry>,
}

impl Host {
    pub(crate) fn is_opening(&self, id: DocumentId) -> bool {
        self.opening.contains(&id)
    }
}

enum Preview {
    Merge(Buffer, Box<MergeTab>),
    Text(OpenedFile),
    Terminal,
}

impl Foundation {
    fn current_conflict(&self, doc: &Document) -> Option<&Entry> {
        let Repo::Ready(repo) = &self.git.state.repo else {
            return None;
        };
        let path = doc.key()?.path().strip_prefix(&repo.worktree).ok()?;
        self.git
            .state
            .entry_for(path)
            .filter(|entry| matches!(entry, Entry::Conflicted { .. }))
    }

    pub(crate) fn refresh_merge_views(&mut self, cx: &mut Context<Self>) {
        self.merge
            .opening
            .retain(|id| self.documents.get(*id).is_some());
        self.merge
            .text_only
            .retain(|id, _| self.documents.get(*id).is_some());
        if !matches!(self.git.state.repo, Repo::Ready(_)) {
            return;
        }
        let stale: Vec<_> = self
            .documents
            .tabs
            .iter()
            .filter_map(|doc| {
                let merge = doc.merge()?;
                (!merge.perf && !merge.exiting && self.current_conflict(doc) != Some(&merge.entry))
                    .then_some(doc.id)
            })
            .collect();
        for id in stale {
            self.leave_merge(id, Some(STALE), cx);
        }
        if let Some(id) = self.documents.active {
            self.maybe_open_merge(id, cx);
        }
    }

    pub(crate) fn maybe_open_merge(&mut self, id: DocumentId, cx: &mut Context<Self>) {
        let Some(doc) = self.documents.get(id).filter(|doc| {
            !doc.is_diff()
                && doc.view.is_none()
                && !doc.dirty
                && doc.file.is_some()
                && doc.buffer.is_some()
        }) else {
            return;
        };
        if self.merge.opening.contains(&id) {
            return;
        }
        let Some(entry) = self.current_conflict(doc).cloned() else {
            return;
        };
        if self.merge.text_only.get(&id) == Some(&entry) {
            return;
        }
        let Some(session) = &self.git.session else {
            return;
        };
        let repo = Arc::clone(&session.repo);
        let task_repo = Arc::clone(&repo);
        let task_entry = entry.clone();
        let path = doc.path.clone();
        let version = doc.version;
        self.merge.opening.insert(id);
        let task = cx.background_executor().spawn(async move {
            // Missing sides have no whole-file resolution, even if the path
            // no longer exists in the worktree.
            if matches!(&task_entry, Entry::Conflicted { stages: [_, ours, theirs], .. }
                if ours.is_none() || theirs.is_none())
            {
                return Ok(Preview::Terminal);
            }
            let (preview, disk) = task_repo
                .conflict_worktree_preview(&task_entry)
                .map_err(|error| error.to_string())?;
            let (mut buffer, mut merge) = match preview {
                ThreeWay::Regions(regions)
                    if regions.iter().any(|r| matches!(r, Region::Conflict { .. })) =>
                {
                    let Ok(model) = MergeTab::new(task_entry, &regions) else {
                        return Ok(Preview::Terminal);
                    };
                    model
                }
                ThreeWay::Regions(_) => return read_disk(path).map(Preview::Text),
                ThreeWay::Sides {
                    ours: Some(ours),
                    theirs: Some(theirs),
                    ..
                } => MergeTab::from_sides(task_entry, ours, theirs),
                ThreeWay::Sides { .. } => return Ok(Preview::Terminal),
            };
            // An empty base has no newline to establish the result's style.
            let first_newline = disk.iter().position(|&byte| byte == b'\n');
            if let Some(index) = first_newline {
                buffer.set_line_ending(if index > 0 && disk[index - 1] == b'\r' {
                    LineEnding::Crlf
                } else {
                    LineEnding::Lf
                });
            }
            merge.original = disk;
            Ok(Preview::Merge(buffer, Box::new(merge)))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.merge.opening.remove(&id);
                if this
                    .git
                    .session
                    .as_ref()
                    .is_none_or(|session| !Arc::ptr_eq(&session.repo, &repo))
                {
                    return;
                }
                this.flush_document_syntax(id, cx);
                let Some(doc) = this.documents.get(id) else {
                    return;
                };
                if doc.version != version
                    || doc.dirty
                    || doc.view.is_some()
                    || doc.file.is_none()
                    || this.current_conflict(doc) != Some(&entry)
                {
                    return;
                }
                match result {
                    Ok(Preview::Merge(buffer, merge)) => {
                        let doc = this.documents.get_mut(id).unwrap();
                        if doc.replace_merge_buffer(buffer).is_ok() {
                            doc.view = Some(GitView::Merge(*merge));
                            doc.dirty = true;
                            doc.changes = Default::default();
                            if doc.merge().unwrap().whole_file.is_some() {
                                doc.read_only_reason = Some("Choose a whole-file side".into());
                            }
                        }
                    }
                    Ok(Preview::Text(opened)) => {
                        this.merge.text_only.insert(id, entry);
                        match this
                            .documents
                            .get_mut(id)
                            .unwrap()
                            .finish_merge_reload(opened)
                        {
                            Ok(()) => this.merge_notice(TEXT_ONLY, cx),
                            Err(error) => this.merge_notice(&error, cx),
                        }
                    }
                    Ok(Preview::Terminal) => {
                        this.merge.text_only.insert(id, entry);
                        this.merge_notice(TERMINAL, cx);
                    }
                    Err(error) => {
                        this.merge.text_only.insert(id, entry);
                        this.merge_notice(&error, cx);
                    }
                }
                this.request_syntax(id, Vec::new(), cx);
                this.sync_language_server(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn resolve_conflicts(&mut self, cx: &mut Context<Self>) {
        let Repo::Ready(repo) = &self.git.state.repo else {
            return;
        };
        let active = self.documents.active();
        let current = active.and_then(|doc| self.current_conflict(doc));
        let other = || {
            repo.entries
                .iter()
                .find(|entry| matches!(entry, Entry::Conflicted { .. }) && Some(*entry) != current)
        };
        let entry = if active.is_some_and(|doc| doc.merge().is_some()) {
            other().or(current)
        } else {
            current.or_else(other)
        };
        let Some(Entry::Conflicted {
            path,
            stages: [_, ours, theirs],
            ..
        }) = entry
        else {
            return;
        };
        if ours.is_none() || theirs.is_none() {
            self.merge_notice(TERMINAL, cx);
            return;
        }
        let path = repo.worktree.join(path);
        if let Some(doc) = self
            .documents
            .tabs
            .iter()
            .find(|doc| doc.matches_file_path(&path))
        {
            self.merge.text_only.remove(&doc.id);
        }
        self.open_document(path, cx);
    }

    pub(crate) fn merge_action_context(&self, context: &mut ActionContext) {
        context.git_conflicts = self.git.has_conflicts();
        let Some(doc) = self.documents.active() else {
            return;
        };
        let Some(merge) = doc.merge().filter(|merge| !merge.exiting) else {
            return;
        };
        context.git_merge_view = !merge.perf;
        context.git_merge_whole_file = merge.whole_file.is_some();
        let chunk = merge.chunk_at(doc.selections.selections[0].head);
        context.git_merge_chunk = chunk.is_some_and(|index| {
            merge.side_available(index, PaneSide::Left)
                || merge.side_available(index, PaneSide::Right)
        });
    }

    pub(crate) fn choose_merge_chunk(
        &mut self,
        index: usize,
        choice: ChunkChoice,
        cx: &mut Context<Self>,
    ) {
        if self.dialog.is_some() {
            return;
        }
        self.flush_pending_command(cx);
        self.commit_composition();
        let now = self.input_now();
        let Some(id) = self.documents.active else {
            return;
        };
        let doc = self.documents.get_mut(id).unwrap();
        let Some(edit) = doc
            .merge()
            .and_then(|merge| merge.choose(index, choice, &doc.selections))
        else {
            return;
        };
        if doc
            .apply(DocumentEdit::Merge(&edit), EditKind::Isolated, now)
            .is_ok()
        {
            doc.viewport.borrow_mut().reveal_caret = true;
            self.request_syntax(id, Vec::new(), cx);
            self.sync_language_server(cx);
            self.reset_caret(cx);
        }
    }

    fn choose_current_chunk(&mut self, choice: ChunkChoice, cx: &mut Context<Self>) {
        if let Some(index) = self
            .documents
            .active()
            .and_then(|doc| doc.merge()?.chunk_at(doc.selections.selections[0].head))
        {
            self.choose_merge_chunk(index, choice, cx);
        }
    }

    pub(crate) fn jump_merge_change(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(doc) = self.documents.active() else {
            return;
        };
        let Some(merge) = doc.merge() else { return };
        let head = doc.selections.selections[0].head;
        let target = if forward {
            merge.chunks.iter().find(|chunk| chunk.range().start > head)
        } else {
            merge
                .chunks
                .iter()
                .rev()
                .find(|chunk| chunk.range().start < head)
        };
        if let Some(byte) = target.map(|chunk| chunk.range().start) {
            self.select_at(byte, false, false, cx);
        }
    }

    fn edit_merge_as_text(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.documents.active {
            self.leave_merge(id, None, cx);
        }
    }

    fn leave_merge(
        &mut self,
        id: DocumentId,
        notice: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        self.flush_document_syntax(id, cx);
        if self.documents.active == Some(id) {
            self.commit_composition();
        }
        let Some(doc) = self.documents.get_mut(id) else {
            return;
        };
        let Some(merge) = doc
            .merge_mut()
            .filter(|merge| !merge.exiting && !merge.perf)
        else {
            return;
        };
        self.merge.text_only.insert(id, merge.entry.clone());
        if merge.typed {
            doc.view = None;
            if let Some(notice) = notice {
                self.merge_notice(notice, cx);
            }
            cx.notify();
            return;
        }
        merge.exiting = true;
        let path = doc.path.clone();
        let task = cx
            .background_executor()
            .spawn(async move { read_disk(path) });
        cx.spawn(async move |this, cx| {
            let opened = task.await;
            let _ = this.update(cx, |this, cx| {
                this.complete_merge_reload(id, opened, notice, cx)
            });
        })
        .detach();
        cx.notify();
    }

    fn complete_merge_reload(
        &mut self,
        id: DocumentId,
        opened: Result<OpenedFile, String>,
        notice: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.documents.get_mut(id) else {
            return;
        };
        if doc.merge().is_none() {
            return;
        }
        match opened.and_then(|opened| doc.finish_merge_reload(opened)) {
            Ok(()) => {
                self.request_syntax(id, Vec::new(), cx);
                self.sync_language_server(cx);
                if let Some(notice) = notice {
                    self.merge_notice(notice, cx);
                }
            }
            Err(error) => {
                if let Some(notice) = notice {
                    doc.view = None;
                    doc.read_only_reason = doc
                        .file
                        .as_ref()
                        .and_then(|disk| disk.read_only_reason())
                        .map(str::to_owned);
                    self.merge_notice(
                        &format!("{notice}. Could not reload from disk: {error}"),
                        cx,
                    );
                } else if let Some(merge) = doc.merge_mut() {
                    merge.exiting = false;
                    self.merge_notice(&error, cx);
                }
            }
        }
        self.reset_caret(cx);
        cx.notify();
    }

    fn merge_notice(&mut self, message: &str, cx: &mut Context<Self>) {
        self.git.state.result_line = Some(message.into());
        if self.dialog.is_none() {
            self.replace_dialog(Some(Dialog::notice(
                "Merge conflict".into(),
                message.into(),
            )));
        }
        cx.notify();
    }

    fn request_mark_resolved(&mut self, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            return;
        }
        self.flush_pending_command(cx);
        self.commit_composition();
        let Some(doc) = self.documents.active() else {
            return;
        };
        let Some(merge) = doc.merge().filter(|merge| !merge.exiting && !merge.perf) else {
            return;
        };
        if merge.whole_file.is_some() && merge.unresolved() != 0 {
            return;
        }
        let id = doc.id;
        let unresolved = merge.unresolved();
        if unresolved == 0 {
            self.mark_resolved(id, cx);
        } else {
            let mut dialog = Dialog::notice(
                "Mark resolved?".into(),
                format!(
                    "{unresolved} conflict chunks remain unresolved. Stage the current result?"
                ),
            );
            dialog.document = Some(id);
            dialog.buttons = vec![
                Button {
                    choice: Choice::Cancel,
                    title: "Cancel",
                    primary: false,
                },
                Button {
                    choice: Choice::MarkResolved,
                    title: "Mark Resolved",
                    primary: true,
                },
            ];
            self.replace_dialog(Some(dialog));
            cx.notify();
        }
    }

    pub(crate) fn confirm_mark_resolved(&mut self, cx: &mut Context<Self>) {
        let id = self.dialog.as_ref().and_then(|dialog| {
            dialog
                .buttons
                .iter()
                .any(|button| button.choice == Choice::MarkResolved)
                .then_some(dialog.document)
                .flatten()
        });
        if let Some(id) = id {
            self.dialog = None;
            self.mark_resolved(id, cx);
        }
    }

    fn mark_resolved(&mut self, id: DocumentId, cx: &mut Context<Self>) {
        let Some(doc) = self.documents.get(id).filter(|doc| doc.file.is_some()) else {
            return;
        };
        let Some(merge) = doc.merge().filter(|merge| !merge.exiting && !merge.perf) else {
            return;
        };
        let Some(bytes) = merge.result(doc.buffer.as_ref().unwrap()) else {
            return;
        };
        let Some(session) = &self.git.session else {
            return;
        };
        let history = Arc::clone(&session.history);
        let recorder = self.history_recorder();
        let entry = merge.entry.clone();
        let expected = merge.original.clone();
        let path = doc.path.clone();
        let sent = self.git_write(
            "Mark Resolved",
            false,
            move |repo, _, _| {
                repo.resolve_conflict_with_publication(
                    &entry,
                    &history,
                    &expected,
                    &bytes,
                    |path, bytes, before| {
                        expect_git_write(recorder.as_ref(), path, bytes, before, "Resolve Conflict")
                    },
                )?;
                Ok(read_disk(path))
            },
            move |this, result: Result<_, GitError>, cx| {
                if this
                    .dialog
                    .as_ref()
                    .is_some_and(|dialog| dialog.busy && dialog.document == Some(id))
                {
                    this.dialog = None;
                }
                match result {
                    Ok(opened) => {
                        this.complete_merge_reload(id, opened, None, cx);
                    }
                    Err(error) => {
                        if let Some(merge) =
                            this.documents.get_mut(id).and_then(|doc| doc.merge_mut())
                        {
                            merge.exiting = false;
                        }
                        match error {
                            GitError::StalePatch => this.merge_notice(STALE, cx),
                            error => {
                                let message = this
                                    .git
                                    .state
                                    .result_line
                                    .clone()
                                    .unwrap_or_else(|| error.to_string());
                                this.merge_notice(&message, cx);
                            }
                        }
                    }
                }
            },
        );
        if sent {
            self.documents
                .get_mut(id)
                .unwrap()
                .merge_mut()
                .unwrap()
                .exiting = true;
            let mut dialog = Dialog::notice(
                "Marking resolved…".into(),
                "Writing and staging the result.".into(),
            );
            dialog.document = Some(id);
            dialog.busy = true;
            self.replace_dialog(Some(dialog));
            cx.notify();
        }
    }
}

impl Foundation {
    pub(crate) fn merge_view(
        &self,
        editor_focused: bool,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let doc = self.documents.active()?;
        let merge = doc.merge()?;
        let middle = doc.buffer.as_ref()?;
        let s = &a.scales;
        let c = &a.theme.color;
        let (_, scroll_y, viewport_height) = {
            let viewport = doc.viewport.borrow();
            (viewport.x, viewport.y, viewport.height)
        };
        let row_height = s.typography.code_md.line;
        let row_top = (scroll_y / row_height) as usize;
        let map = self.visible_display_map(None)?;
        let (middle_top, anchor_row) = match map.text_line(row_top) {
            Some(line) => (line, row_top),
            // Align the sides with the declaration text below the lens.
            None => (map.to_buffer(row_top), row_top + 1),
        };
        let middle_top = middle_top.min(middle.line_count() - 1);
        let remainder = scroll_y - anchor_row as f32 * row_height;
        let visible_rows =
            (f32::from(window.viewport_size().height) / row_height).ceil() as usize + 1;
        let active_chunk = merge.chunk_at(doc.selections.selections[0].head);
        let unresolved = merge.unresolved();
        let whole = merge.whole_file.is_some();
        let next = merge
            .chunks
            .iter()
            .any(|chunk| chunk.range().start > doc.selections.selections[0].head);
        let previous = merge
            .chunks
            .iter()
            .any(|chunk| chunk.range().start < doc.selections.selections[0].head);
        let path = match &merge.entry {
            Entry::Conflicted { path, .. } => path,
            _ => &doc.path,
        };
        let header =
            div()
                .h(length(s.metric.diff_header_height))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(length(s.space.step_2))
                .px(length(s.space.step_2))
                .border_b(length(s.border.hairline))
                .border_color(color(c.border_subtle))
                .bg(color(c.surface_chrome))
                .text_size(length(s.typography.ui_sm.size))
                .child(
                    div()
                        .flex_1()
                        .min_w(Pixels::ZERO)
                        .text_ellipsis()
                        .child(path.to_string_lossy().into_owned()),
                )
                .child(
                    div()
                        .id("merge-count")
                        .debug_selector(|| "merge-count".into())
                        .flex_shrink_0()
                        .text_color(color(c.text_secondary))
                        .child(format!("{unresolved} unresolved")),
                )
                .when(!whole, |header| {
                    header
                        .child(
                            diff_button("merge-previous", "Previous", previous, a).on_click(
                                cx.listener(|this, _, _, cx| this.jump_merge_change(false, cx)),
                            ),
                        )
                        .child(diff_button("merge-next", "Next", next, a).on_click(
                            cx.listener(|this, _, _, cx| this.jump_merge_change(true, cx)),
                        ))
                })
                .child(
                    diff_button("merge-edit-text", "Edit as Text", !merge.exiting, a)
                        .on_click(cx.listener(|this, _, _, cx| this.edit_merge_as_text(cx))),
                )
                .child(
                    diff_button(
                        "merge-resolve",
                        "Mark Resolved",
                        !merge.exiting && !merge.perf && (!whole || unresolved == 0),
                        a,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.request_mark_resolved(cx))),
                );
        let labels = div()
            .flex()
            .h(length(s.metric.diff_header_height))
            .flex_shrink_0()
            .border_b(length(s.border.hairline))
            .border_color(color(c.border_subtle))
            .bg(color(c.surface_chrome))
            .text_size(length(s.typography.ui_sm.size))
            .text_color(color(c.text_secondary))
            .child(merge_label("Ours", a))
            .child(div().w(length(s.metric.merge_connector_width)))
            .child(merge_label("Result", a))
            .child(div().w(length(s.metric.merge_connector_width)))
            .child(merge_label("Theirs", a));

        let mut center = pane("merge-result", a);
        if !whole {
            let first = merge
                .chunks
                .partition_point(|chunk| chunk.range().end < middle.line_to_byte(middle_top));
            for chunk in &merge.chunks[first..] {
                let start = map.to_display(middle.byte_to_line(chunk.range().start));
                if start > row_top + visible_rows {
                    break;
                }
                let end = map.to_display(middle.byte_to_line(chunk.range().end));
                let end_has_text = usize::from(
                    chunk.range().end
                        != middle.line_to_byte(middle.byte_to_line(chunk.range().end)),
                );
                let rows = (end + end_has_text).saturating_sub(start).max(1);
                center = center.child(
                    div()
                        .absolute()
                        .w_full()
                        .top(length(
                            s.space.step_1 + start as f32 * row_height - scroll_y,
                        ))
                        .h(length(rows as f32 * row_height))
                        .bg(chunk_fill(chunk.unresolved(), a)),
                );
            }
        }
        center = center.children(self.editor(editor_focused && !whole, cx));
        let mut center = Some(center);
        let mut body = div()
            .relative()
            .flex()
            .flex_1()
            .min_h(Pixels::ZERO)
            .overflow_hidden();
        for side in [PaneSide::Left, PaneSide::Right] {
            let source = match side {
                PaneSide::Left => &merge.ours,
                PaneSide::Right => &merge.theirs,
            };
            let first_row = merge
                .map_row(middle, middle_top, side)
                .min(source.line_count() - 1);
            let pane_id = match side {
                PaneSide::Left => "merge-ours",
                PaneSide::Right => "merge-theirs",
            };
            let row_style = RowStyle::new(source.line_count(), a, cx);
            let mut side_pane = pane(pane_id, a);
            let scroll_x = doc.viewport.borrow().x;
            for row in first_row..(first_row + visible_rows).min(source.line_count()) {
                let chunk = merge.side_chunk_at(row, side);
                let fill = chunk.map(|chunk| chunk_fill(chunk.unresolved(), a));
                let text = source.line(row).unwrap().to_string();
                side_pane = side_pane.child(
                    row_style
                        .merge_row(
                            pane_id,
                            row,
                            text.trim_end_matches('\n'),
                            -length(scroll_x),
                            fill,
                        )
                        .absolute()
                        .top(length(
                            s.space.step_1 + (row - first_row) as f32 * row_height - remainder,
                        )),
                );
            }
            let connector_id = match side {
                PaneSide::Left => "merge-left-connector",
                PaneSide::Right => "merge-right-connector",
            };
            let mut connector = div()
                .id(connector_id)
                .relative()
                .flex_shrink_0()
                .w(length(s.metric.merge_connector_width))
                .h_full()
                .overflow_hidden();
            let first = merge
                .chunks
                .partition_point(|chunk| chunk.range().end < middle.line_to_byte(middle_top));
            for (offset, chunk) in merge.chunks[first..].iter().enumerate() {
                let index = first + offset;
                let middle_row = map.to_display(middle.byte_to_line(chunk.range().start));
                let side_row = chunk.side_rows(side).start;
                if middle_row > row_top + visible_rows && side_row > first_row + visible_rows {
                    break;
                }
                let middle_y = s.space.step_1 + middle_row as f32 * row_height - scroll_y;
                let side_y =
                    s.space.step_1 + (side_row as f32 - first_row as f32) * row_height - remainder;
                let fill = chunk_fill(chunk.unresolved(), a);
                let band_top = middle_y.min(side_y);
                connector = connector.child(
                    div()
                        .absolute()
                        .left(length(s.space.step_0))
                        .w_full()
                        .top(length(band_top))
                        .h(length((middle_y - side_y).abs() + row_height))
                        .bg(fill),
                );
                let enabled = merge.side_available(index, side);
                let (accept, accept_label) = match side {
                    PaneSide::Left => {
                        (if whole { "Accept Left" } else { "»" }, "merge-accept-left")
                    }
                    PaneSide::Right => (
                        if whole { "Accept Right" } else { "«" },
                        "merge-accept-right",
                    ),
                };
                if whole {
                    side_pane = side_pane.child(
                        diff_button(accept_label, accept, enabled, a)
                            .absolute()
                            .right(length(s.space.step_2))
                            .bottom(length(s.space.step_2))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.choose_merge_chunk(index, ChunkChoice::Accept(side), cx);
                            })),
                    );
                    continue;
                }
                if enabled {
                    let focus = active_chunk == Some(index);
                    let ignore_label = match side {
                        PaneSide::Left => "merge-ignore-left",
                        PaneSide::Right => "merge-ignore-right",
                    };
                    let buttons = div()
                        .id(("merge-connector-controls", index))
                        .absolute()
                        .w_full()
                        .top(length(middle_y.max(0.)))
                        .h(length(row_height))
                        .flex()
                        .bg(if focus { color(c.fill_selected) } else { fill })
                        .when(focus, |el| {
                            el.border(length(s.border.hairline))
                                .border_color(color(c.focus_ring))
                        })
                        .child(
                            connector_button(accept_label, index, accept, color(c.text_primary), a)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.choose_merge_chunk(index, ChunkChoice::Accept(side), cx);
                                })),
                        )
                        .child(
                            connector_button(ignore_label, index, "×", color(c.diag_error), a)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.choose_merge_chunk(index, ChunkChoice::Ignore(side), cx);
                                })),
                        );
                    connector = connector.child(buttons);
                }
            }
            let side_pane =
                side_pane.on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                    let Some(doc) = this.documents.active() else {
                        return;
                    };
                    let (x, y) = {
                        let viewport = doc.viewport.borrow();
                        (viewport.x, viewport.y)
                    };
                    let offset = event.delta.pixel_delta(length(row_height));
                    this.scroll_editor(x - f32::from(offset.x), y - f32::from(offset.y), cx);
                    cx.stop_propagation();
                }));
            match side {
                PaneSide::Left => {
                    body = body
                        .child(side_pane)
                        .child(connector)
                        .child(center.take().expect("middle pane"))
                }
                PaneSide::Right => body = body.child(connector).child(side_pane),
            }
        }
        let viewport = doc.viewport.clone();
        let owner = cx.entity().downgrade();
        let perf = merge.perf;
        let chunks = merge.chunks.len();
        let frame = canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let viewport = viewport.borrow();
                if viewport.y != scroll_y || viewport.height != viewport_height {
                    let owner = owner.clone();
                    window.on_next_frame(move |_, cx| {
                        let _ = owner.update(cx, |_, cx| cx.notify());
                    });
                } else if perf {
                    crate::measurement::record(|m| {
                        m.git_merge_painted(scroll_y, chunks, crate::measurement::now())
                    });
                }
            },
        )
        .absolute()
        .size_full();
        Some(
            div()
                .id("git-merge")
                .debug_selector(|| "git-merge".into())
                .size_full()
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(header)
                .child(labels)
                .child(body.child(frame)),
        )
    }
}

fn merge_label(label: &'static str, a: &ThemeAdapter) -> Div {
    div()
        .flex_1()
        .min_w(Pixels::ZERO)
        .px(length(a.scales.space.step_2))
        .flex()
        .items_center()
        .child(label)
}

fn pane(id: &'static str, a: &ThemeAdapter) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .relative()
        .flex_1()
        .min_w(Pixels::ZERO)
        .h_full()
        .overflow_hidden()
        .bg(color(a.theme.color.surface_editor))
        .font_family(a.code_family())
        .text_size(length(a.scales.typography.code_md.size))
        .line_height(length(a.scales.typography.code_md.line))
}

fn chunk_fill(unresolved: bool, a: &ThemeAdapter) -> gpui::Hsla {
    let c = &a.theme.color;
    color(if unresolved {
        c.merge_conflict_background
    } else {
        c.merge_resolved_background
    })
}

fn connector_button(
    id: &'static str,
    index: usize,
    label: &'static str,
    ink: gpui::Hsla,
    a: &ThemeAdapter,
) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || format!("{id}-{index}"))
        .w(relative(0.5))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_color(ink)
        .hover(|el| el.bg(color(a.theme.color.fill_hover)))
        .child(label)
}
fn read_disk(path: PathBuf) -> Result<OpenedFile, String> {
    tempest_project::open_file_with_limit(
        path,
        crate::state::file_policy::FILE_THRESHOLDS.max_file_bytes,
    )
    .map_err(|error| error.to_string())
}

pub(crate) fn register(
    el: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    el.when(
        ActionId::ResolveConflicts.spec().enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::ResolveConflicts, window, cx| {
                    this.resolve_conflicts(cx);
                    this.focus_editor(window, cx);
                }),
            )
        },
    )
    .when(ActionId::AcceptLeft.spec().enabled(context, true), |el| {
        el.on_action(cx.listener(|this, _: &actions::AcceptLeft, _, cx| {
            this.choose_current_chunk(ChunkChoice::Accept(PaneSide::Left), cx);
        }))
    })
    .when(ActionId::AcceptRight.spec().enabled(context, true), |el| {
        el.on_action(cx.listener(|this, _: &actions::AcceptRight, _, cx| {
            this.choose_current_chunk(ChunkChoice::Accept(PaneSide::Right), cx);
        }))
    })
    .when(ActionId::AcceptBoth.spec().enabled(context, true), |el| {
        el.on_action(cx.listener(|this, _: &actions::AcceptBoth, _, cx| {
            this.choose_current_chunk(ChunkChoice::Both, cx);
        }))
    })
    .when(ActionId::MarkResolved.spec().enabled(context, true), |el| {
        el.on_action(
            cx.listener(|this, _: &actions::MarkResolved, _, cx| this.request_mark_resolved(cx)),
        )
    })
}
