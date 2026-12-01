//! The dock's commit workflow uses the same repository session as the editor.
use std::{
    fs::File,
    io::{self, Read},
    sync::{Arc, Weak},
};

use gpui::{prelude::*, *};
use gpui_component::scroll::{Scrollbar, ScrollbarMode};
use tempest_diff::{FileChange, FileDiff};
use tempest_git::{
    Cancel, Change, DiffTarget, GitError, LogQuery, LogRefs, Progress, PushOptions, Repository,
    Sequence, SyncError,
};
use tempest_text::{EditCommand, EditKind};

use crate::{
    foundation::Foundation,
    state::{
        commit::{CommitModel, FileRow, Group, Preview, PreviewItem, can_stage_hunks},
        diff_view::RowKind,
        dock::ToolWindowId,
        documents::DocumentId,
        git::Repo,
        git_view::DiffBase,
        line_input::LineInput,
        vcs::{Feedback, NextStep, SyncOperation},
    },
    theme_adapter::{ThemeAdapter, color, length, no_fill},
};

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(crate) enum Focus {
    #[default]
    Files,
    Preview,
    Message,
    Buttons,
}

#[derive(Default)]
pub(crate) struct Host {
    pub(crate) model: Option<CommitModel>,
    pub(crate) focus: Focus,
    #[cfg(test)]
    pub(crate) model_builds: usize,
    repository: Option<Weak<Repository>>,
    visible: bool,
    snapshot: Option<u64>,
    input_refresh: u64,
    amend_head: Option<String>,
    published: Option<bool>,
    update_project: bool,
    scroll: Point<Pixels>,
    message_bounds: Option<Bounds<Pixels>>,
    files_scroll: UniformListScrollHandle,
    preview_request: Option<(FileRow, u64)>,
    preview_error: Option<(std::path::PathBuf, String)>,
    preview_scroll: UniformListScrollHandle,
    preview_cursor: usize,
    preview_save: Option<PreviewSave>,
}

const PUSHED: &str = "The current commit is already on the upstream branch";
const CHECKING_UPSTREAM: &str = "Checking whether the current commit is on the upstream branch";

impl Foundation {
    pub(crate) fn advance_commit_scene(
        &mut self,
        kind: crate::state::scenes::GitScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::state::scenes::GitScene;
        if !self.commit_visible() {
            self.toggle_tool_window(ToolWindowId::Commit, window, cx);
            return;
        }
        let Some(model) = &mut self.commit.model else {
            return;
        };
        match kind {
            GitScene::CommitWindow if model.message.buffer.is_empty() => {
                model.message = LineInput::multiline("Tune the cache rollout");
                cx.notify();
            }
            GitScene::CommitWindow => {
                if let Some(index) = model
                    .rows
                    .iter()
                    .position(|row| row.group == Group::Unstaged)
                {
                    if selected_index(model) != Some(index) {
                        model.select(index);
                        cx.notify();
                    } else if model.selected_lines(0).is_empty()
                        && let Some(preview) = &model.preview
                        && let Some(line) = preview.rows.first().and_then(|rows| {
                            rows.iter().find(|row| row.row.kind != RowKind::Context)
                        })
                    {
                        model.toggle_line(0, line.hunk_line);
                        cx.notify();
                    }
                }
            }
            GitScene::CommitComposing if model.message.composition().is_none() => {
                model.message = LineInput::multiline("Tune the cache rollout\nAdd ");
                self.focus_commit(Focus::Message, window, cx);
                self.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
            }
            GitScene::CommitAmend if !model.amend => self.toggle_commit_amend(cx),
            _ => {}
        }
    }

    pub(crate) fn commit_scene_ready(&self, kind: crate::state::scenes::GitScene) -> bool {
        use crate::state::scenes::GitScene;
        self.commit_visible()
            && self.commit.model.as_ref().is_some_and(|model| match kind {
                GitScene::CommitWindow => {
                    model.rows.len() >= 3
                        && !model.message.buffer.is_empty()
                        && model
                            .preview
                            .as_ref()
                            .is_some_and(|preview| preview.row.group == Group::Unstaged)
                        && model.selected_lines(0).len() == 1
                }
                GitScene::CommitComposing => {
                    model.message.composition().is_some() && self.commit.message_bounds.is_some()
                }
                GitScene::CommitAmend => model.amend && self.commit.published.is_some(),
                _ => false,
            })
    }

    fn commit_visible(&self) -> bool {
        self.dock.showing(ToolWindowId::Commit)
    }

    fn commit_focused(&self) -> bool {
        self.tool_window_focused(ToolWindowId::Commit) && self.clone_dialog.is_none()
    }

    pub(crate) fn commit_message_focused(&self) -> bool {
        self.commit_focused()
            && self.commit.focus == Focus::Message
            && self.commit.model.as_ref().is_some_and(|model| !model.busy)
    }

    pub(crate) fn sync_commit(&mut self, cx: &mut Context<Self>) {
        self.sync_commit_state(false, cx);
    }

    pub(crate) fn sync_commit_after_write(&mut self, cx: &mut Context<Self>) {
        self.sync_commit_state(true, cx);
    }

    fn sync_commit_state(&mut self, write_finished: bool, cx: &mut Context<Self>) {
        let repository = self
            .git
            .session
            .as_ref()
            .map(|session| Arc::downgrade(&session.repo));
        if !matches!(
            (&self.commit.repository, &repository),
            (Some(previous), Some(next)) if previous.ptr_eq(next)
        ) && (self.commit.repository.is_some() || repository.is_some())
        {
            self.commit = Host {
                repository,
                ..Host::default()
            };
        }
        let visible = self.commit_visible();
        let opened = visible && !self.commit.visible;
        self.commit.visible = visible;
        if !visible {
            return;
        }
        if opened {
            self.request_git_status();
            self.commit.preview_request = None;
        }
        let Repo::Ready(ready) = &self.git.state.repo else {
            self.commit.model = None;
            self.commit.snapshot = None;
            return;
        };
        let generation = self.git.status_generation;
        let status_changed = self.commit.snapshot != Some(generation);
        if !status_changed && !opened && !write_finished {
            return;
        }
        self.commit.input_refresh += 1;
        let input_refresh = self.commit.input_refresh;
        if status_changed {
            self.commit.snapshot = Some(generation);
            #[cfg(test)]
            {
                self.commit.model_builds += 1;
            }
            if let Some(model) = &mut self.commit.model {
                model.refresh(&ready.entries);
            } else {
                self.commit.model = Some(CommitModel::from_status(&ready.entries));
            }
        }
        let model = self.commit.model.as_mut().unwrap();
        model.update_sequence(&ready.sequence, None);
        if model.amend && !model.busy && self.commit.amend_head != ready.head.oid {
            model.toggle_amend(None);
            model.error = Some("HEAD changed while preparing the amendment".into());
            self.commit.amend_head = None;
            self.commit.published = None;
        }
        let read_merge_message = model.can_prefill_merge_message();
        let amend_head = ready.head.oid.clone().filter(|_| model.amend);
        if read_merge_message {
            self.git_read(
                Repository::merge_message,
                move |this, result, cx| {
                    if this.commit.input_refresh == input_refresh
                        && this.git.status_generation == generation
                        && let Repo::Ready(ready) = &this.git.state.repo
                        && let Some(model) = &mut this.commit.model
                    {
                        match result {
                            Ok(message) => {
                                model.update_sequence(&ready.sequence, message.as_deref())
                            }
                            Err(error) => model.error = Some(error.to_string()),
                        }
                        cx.notify();
                    }
                },
                cx,
            );
        }
        if let Some(head) = amend_head {
            self.check_amend_upstream(head, cx);
        }
    }

    fn check_amend_upstream(&mut self, head: String, cx: &mut Context<Self>) {
        self.commit.published = None;
        let input_refresh = self.commit.input_refresh;
        let generation = self.git.status_generation;
        self.git_read(
            move |repo| head_is_on_upstream(repo, &head),
            move |this, result, cx| {
                if this.commit.input_refresh == input_refresh
                    && this.git.status_generation == generation
                    && let Some(model) = this.commit.model.as_mut().filter(|model| model.amend)
                {
                    match result {
                        Ok(published) => this.commit.published = Some(published),
                        Err(error) => model.error = Some(error.to_string()),
                    }
                    cx.notify();
                }
            },
            cx,
        );
    }

    pub(crate) fn toggle_commit_amend(&mut self, cx: &mut Context<Self>) {
        let Some(model) = self.commit.model.as_mut().filter(|model| !model.busy) else {
            return;
        };
        if model.amend {
            model.toggle_amend(None);
            self.commit.amend_head = None;
            self.commit.published = None;
            cx.notify();
            return;
        }
        let Repo::Ready(ready) = &self.git.state.repo else {
            return;
        };
        let Some(head) = ready.head.oid.clone() else {
            return;
        };
        let checked_head = head.clone();
        let epoch = self.commit.snapshot;
        self.git_read(
            move |repo| {
                repo.head_message()
                    .map(|message| (message, head_is_on_upstream(repo, &checked_head)))
            },
            move |this, result, cx| {
                if this.commit.snapshot == epoch
                    && let Some(model) = this
                        .commit
                        .model
                        .as_mut()
                        .filter(|model| !model.amend && !model.busy)
                {
                    match result {
                        Ok((message, published)) => {
                            model.toggle_amend(message.as_deref());
                            if model.amend {
                                this.commit.amend_head = Some(head);
                            }
                            match published {
                                Ok(published) => this.commit.published = Some(published),
                                Err(error) => model.error = Some(error.to_string()),
                            }
                        }
                        Err(error) => model.error = Some(error.to_string()),
                    }
                    cx.notify();
                }
            },
            cx,
        );
    }

    pub(crate) fn commit_push_blocker(&self) -> Option<&'static str> {
        self.commit.model.as_ref().filter(|model| model.amend)?;
        match self.commit.published {
            Some(false) => None,
            Some(true) => Some(PUSHED),
            None => Some(CHECKING_UPSTREAM),
        }
    }

    pub(crate) fn submit_commit(&mut self, push: bool, cx: &mut Context<Self>) {
        if push && self.commit_push_blocker().is_some() {
            return;
        }
        let Some(model) = self
            .commit
            .model
            .as_ref()
            .filter(|model| model.can_commit())
        else {
            return;
        };
        if model.message.composition().is_some() {
            return;
        }
        let message = model.message.buffer.serialize();
        let amend = model.amend;
        let amend_head = self.commit.amend_head.clone();
        let queued = self.git_write(
            if push { "Commit and Push" } else { "Commit" },
            push,
            move |repo, progress, cancel| {
                if amend {
                    let actual_head = repo.status()?.head.oid;
                    if actual_head != amend_head {
                        return Err(GitError::Failed {
                            code: None,
                            stderr: "HEAD changed while preparing the amendment".into(),
                        });
                    }
                    // Recheck in the serialized job in case a fetch or an external
                    // Git operation changed the tracking ref since the checkbox.
                    if push
                        && let Some(head) = actual_head.as_deref()
                        && head_is_on_upstream(repo, head)
                            .map_err(|error| GitError::Parse(error.to_string()))?
                    {
                        return Ok(CommitOutcome::Published);
                    }
                }
                repo.commit_cancellable(&message, amend, cancel)?;
                Ok::<_, GitError>(CommitOutcome::Committed(
                    push.then(|| push_commit(repo, progress, cancel)),
                ))
            },
            move |this, result, cx| {
                let Some(model) = &mut this.commit.model else {
                    return;
                };
                model.busy = false;
                match result {
                    Ok(CommitOutcome::Published) => this.commit.published = Some(true),
                    Err(error) => model.error = Some(error.to_string()),
                    Ok(CommitOutcome::Committed(feedback)) => {
                        model.toggle_amend(None);
                        model.message = LineInput::multiline("");
                        this.commit.amend_head = None;
                        this.commit.published = None;
                        let status = match feedback {
                            Some(Feedback::Dialog { title, body, next }) => {
                                model.error = Some(format!("{title}. {body}"));
                                this.commit.update_project =
                                    !amend && next == Some(NextStep::UpdateProject);
                                "Committed".into()
                            }
                            Some(Feedback::Status(message)) => format!("Committed. {message}"),
                            None => "Committed".into(),
                        };
                        this.git.state.result_line = Some(status);
                    }
                }
                cx.notify();
            },
        );
        if queued {
            self.commit.model.as_mut().unwrap().busy = true;
            self.clear_commit_error();
            cx.notify();
        }
    }

    fn clear_commit_error(&mut self) {
        self.commit.model.as_mut().unwrap().error = None;
        self.commit.update_project = false;
    }

    pub(crate) fn stage_commit_file(&mut self, row: FileRow, cx: &mut Context<Self>) {
        if row.group == Group::Conflicted
            || self.commit.model.as_ref().is_none_or(|model| model.busy)
        {
            return;
        }
        let queued = self.git_write(
            if row.group == Group::Staged {
                "Unstage File"
            } else {
                "Stage File"
            },
            false,
            move |repo, _, _| {
                let mut paths = vec![row.path.as_path()];
                if (row.group == Group::Staged || row.change == Some(Change::Renamed))
                    && let Some(original) = &row.orig_path
                {
                    paths.push(original);
                }
                if row.group == Group::Staged {
                    repo.unstage(&paths)
                } else {
                    repo.stage(&paths)
                }
            },
            |this, result, cx| this.finish_commit_staging(result, cx),
        );
        if queued {
            self.commit.model.as_mut().unwrap().busy = true;
            self.clear_commit_error();
            cx.notify();
        }
    }

    fn finish_commit_staging(&mut self, result: Result<(), GitError>, cx: &mut Context<Self>) {
        if let Some(model) = &mut self.commit.model {
            model.busy = false;
            model.error = match result {
                Err(GitError::StalePatch) => {
                    self.commit.preview_request = None;
                    model.set_preview(None);
                    Some("Changes moved — select again".into())
                }
                Err(error) => Some(error.to_string()),
                Ok(()) => None,
            };
        }
        cx.notify();
    }

    pub(crate) fn focus_commit(
        &mut self,
        focus: Focus,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.commit_message_focused() && focus != Focus::Message {
            self.commit_composition();
        }
        self.commit.focus = focus;
        self.focus_tool_window(ToolWindowId::Commit, window, cx);
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    pub(crate) fn commit_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.commit_focused() || self.commit.model.is_none() {
            return false;
        }
        let key = &event.keystroke;
        let composing = self.commit_message_focused()
            && self
                .text_target()
                .is_some_and(|input| input.composition().is_some());
        if composing && matches!(key.key.as_str(), "enter" | "tab" | "escape") {
            if key.key == "escape" {
                self.clear_composition();
            } else {
                self.commit_composition();
            }
            self.reset_caret(cx);
        } else if key.key == "tab"
            && !key.modifiers.platform
            && !key.modifiers.alt
            && !key.modifiers.control
        {
            let order = [Focus::Files, Focus::Preview, Focus::Message, Focus::Buttons];
            let index = order
                .iter()
                .position(|focus| *focus == self.commit.focus)
                .unwrap();
            self.focus_commit(
                order[(index + if key.modifiers.shift { 3 } else { 1 }) % order.len()],
                window,
                cx,
            );
        } else if key.key == "enter" && self.commit_message_focused() {
            if key.modifiers.platform {
                self.submit_commit(false, cx);
            } else {
                self.edit(EditCommand::Newline, EditKind::Typing, cx);
            }
        } else if self.commit_message_focused()
            && key.key != "escape"
            && self.line_input_key(event, cx)
        {
            // Shared line-field movement and deletion.
        } else if key.modifiers == Modifiers::default() {
            match (self.commit.focus, key.key.as_str()) {
                (Focus::Files, "up" | "down") => {
                    let model = self.commit.model.as_mut().unwrap();
                    if !model.rows.is_empty() {
                        let index = selected_index(model).unwrap_or(0);
                        let next = if key.key == "up" {
                            index.saturating_sub(1)
                        } else {
                            (index + 1).min(model.rows.len() - 1)
                        };
                        model.select(next);
                        let headers = file_list_headers(&model.rows);
                        let item = next + headers.partition_point(|(first, _)| *first <= next);
                        self.commit
                            .files_scroll
                            .scroll_to_item(item, ScrollStrategy::Nearest);
                        cx.notify();
                    }
                }
                (Focus::Files, "space" | "enter") => {
                    if let Some(row) = self.selected_commit_file() {
                        if key.key == "enter" || row.group == Group::Conflicted {
                            self.open_commit_diff(&row, window, cx);
                        } else {
                            self.stage_commit_file(row, cx);
                        }
                    }
                }
                (Focus::Preview, key) => {
                    if !self.commit_preview_key(key, window, cx) {
                        return false;
                    }
                }
                (Focus::Buttons, "enter" | "space") => self.submit_commit(false, cx),
                _ => return false,
            }
        } else {
            return false;
        }
        window.notify_text_input_changed(&self.focus_handle);
        true
    }

    fn selected_commit_file(&self) -> Option<FileRow> {
        let model = self.commit.model.as_ref()?;
        selected_index(model).map(|index| model.rows[index].clone())
    }

    fn open_commit_conflict(&mut self, row: &FileRow, window: &mut Window, cx: &mut Context<Self>) {
        if let Repo::Ready(ready) = &self.git.state.repo {
            let path = ready.worktree.join(&row.path);
            self.focus_editor(window, cx);
            self.open_document(path, cx);
        }
    }

    pub(crate) fn commit_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let Some(model) = &self.commit.model else {
            return crate::dock_panels::empty_panel(ToolWindowId::Commit, a);
        };
        let s = &a.scales;
        let c = &a.theme.color;
        let min = length(s.space.step_0);
        let headers = file_list_headers(&model.rows);
        let files = uniform_list(
            "commit-file-list",
            model.rows.len() + headers.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let a = cx.global::<ThemeAdapter>();
                let model = this.commit.model.as_ref().unwrap();
                range
                    .map(|mut index| {
                        // Each header shifts the remaining file indices by one.
                        for &(first, name) in &headers {
                            if index < first {
                                break;
                            }
                            if index == first {
                                return div()
                                    .flex()
                                    .items_center()
                                    .w_full()
                                    .h(length(a.scales.metric.tree_row_height))
                                    .px(length(a.scales.space.step_2))
                                    .text_color(color(a.theme.color.text_secondary))
                                    .child(name)
                                    .into_any_element();
                            }
                            index -= 1;
                        }
                        this.commit_file_row(index, &model.rows[index], a, cx)
                            .into_any_element()
                    })
                    .collect()
            }),
        )
        .size_full()
        .track_scroll(&self.commit.files_scroll);
        let tree = div()
            .id("commit-files")
            .debug_selector(|| "commit-files".into())
            .border(length(s.border.hairline))
            .border_color(color(
                if self.commit_focused() && self.commit.focus == Focus::Files {
                    c.focus_ring
                } else {
                    c.border_subtle
                },
            ))
            .size_full()
            .overflow_hidden()
            .child(files);
        div()
            .id("commit-panel")
            .debug_selector(|| "commit-panel".into())
            .flex()
            .size_full()
            .min_h(min)
            .bg(color(c.surface_chrome))
            .child(
                div()
                    .id("commit-controls")
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .w(length(s.metric.commit_list_width))
                    .flex_shrink_0()
                    .p(length(s.space.step_2))
                    .gap(length(s.space.step_1))
                    .border_r(length(s.border.hairline))
                    .border_color(color(c.border_subtle))
                    .child(
                        div()
                            .relative()
                            .min_h(length(s.metric.toolbar_button_height))
                            .flex_1()
                            .child(tree)
                            .child(
                                Scrollbar::vertical(&self.commit.files_scroll)
                                    .mode(ScrollbarMode::Always)
                                    .styles(|style| {
                                        style
                                            .track(|style| {
                                                style
                                                    .width(length(s.metric.scrollbar_width))
                                                    .bg(no_fill())
                                                    .border_color(no_fill())
                                            })
                                            .thumb(|style| {
                                                style
                                                    .width(length(
                                                        s.metric.scrollbar_width
                                                            - s.metric.scrollbar_inset,
                                                    ))
                                                    .inset(length(s.metric.scrollbar_inset))
                                                    .radius(length(s.radius.full))
                                                    .bg(color(c.scrollbar_thumb))
                                            })
                                    }),
                            ),
                    )
                    .child(self.commit_message(a, cx))
                    .child(self.commit_buttons(a, cx)),
            )
            .child(self.commit_preview_view(a, cx))
            .into_any_element()
    }

    fn commit_file_row(
        &self,
        index: usize,
        row: &FileRow,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let s = &a.scales;
        let c = &a.theme.color;
        let model = self.commit.model.as_ref().unwrap();
        let selected = model
            .selected
            .as_ref()
            .is_some_and(|(group, path)| *group == row.group && *path == row.path);
        let state = match row.group {
            Group::Staged => Check::On,
            Group::Unstaged
                if model
                    .rows
                    .iter()
                    .take_while(|other| other.group == Group::Staged)
                    .any(|other| other.path == row.path) =>
            {
                Check::Partial
            }
            _ => Check::Off,
        };
        let (status, ink) = match (row.group, row.change) {
            (Group::Conflicted, _) => ("U", c.diag_error),
            (Group::Unversioned, _) => ("?", c.text_muted),
            (_, Some(Change::Added)) => ("A", c.git_added),
            (_, Some(Change::Deleted)) => ("D", c.git_deleted),
            (_, Some(Change::Renamed)) => ("R", c.git_modified),
            (_, Some(Change::Copied)) => ("C", c.git_modified),
            _ => ("M", c.git_modified),
        };
        let target = row.clone();
        let file = row.clone();
        div()
            .id(("commit-file", index))
            .debug_selector(move || format!("commit-file-{index}"))
            .flex()
            .items_center()
            .gap(length(s.space.step_2))
            .px(length(s.space.step_2))
            .w_full()
            .h(length(s.metric.tree_row_height))
            .cursor_pointer()
            .when(selected, |el| el.bg(color(c.fill_selected)))
            .when(!selected, |el| {
                el.hover(|style| style.bg(color(c.fill_hover)))
            })
            .when(row.group != Group::Conflicted, |el| {
                let partial = matches!(state, Check::Partial);
                el.child(
                    div()
                        .when(partial, |el| {
                            el.debug_selector(move || format!("commit-file-partial-{index}"))
                        })
                        .child(
                            checkbox("commit-file-checkbox", state, !model.busy, a)
                                .debug_selector(move || format!("commit-file-checkbox-{index}"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.focus_commit(Focus::Files, window, cx);
                                    this.commit.model.as_mut().unwrap().select(index);
                                    this.stage_commit_file(target.clone(), cx);
                                })),
                        ),
                )
            })
            .child(div().text_color(color(ink)).child(status))
            .child(
                div()
                    .min_w(length(s.space.step_0))
                    .truncate()
                    .child(row.path.to_string_lossy().into_owned()),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.focus_commit(Focus::Files, window, cx);
                if let Some(model) = &mut this.commit.model {
                    model.select(index);
                }
                if file.group == Group::Conflicted || event.click_count() == 2 {
                    this.open_commit_diff(&file, window, cx);
                }
            }))
    }

    fn commit_buttons(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let model = self.commit.model.as_ref().unwrap();
        let s = &a.scales;
        let c = &a.theme.color;
        let can_commit = model.can_commit();
        let blocker = self.commit_push_blocker();
        let can_amend = !model.busy
            && matches!(&self.git.state.repo, Repo::Ready(ready) if ready.head.oid.is_some() && matches!(ready.sequence, Sequence::None));
        let progress = self.git.state.activity.as_ref().filter(|activity| {
            model.busy && matches!(activity.title.as_str(), "Commit" | "Commit and Push")
        });
        div()
            .id("commit-buttons")
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(length(s.space.step_2))
            .when_some(progress, |el, activity| {
                let percent = activity.percent.map(|value| format!("{value}%"));
                let text = [
                    Some(activity.title.as_str()),
                    activity.remote.as_deref(),
                    activity.phase.as_deref(),
                    percent.as_deref(),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ");
                el.child(
                    div()
                        .id("commit-progress")
                        .flex()
                        .items_center()
                        .child(div().flex_1().truncate().child(text))
                        .when(activity.cancellable, |el| {
                            el.child(
                                button("commit-cancel", "Cancel", true, false, a)
                                    .on_click(cx.listener(|this, _, _, _| this.cancel_git_write())),
                            )
                        }),
                )
            })
            .when_some(model.error.clone(), |el, error| {
                el.child(
                    div()
                        .id("commit-error")
                        .debug_selector(|| "commit-error".into())
                        .border_l(length(s.border.indicator))
                        .border_color(color(c.diag_error))
                        .px(length(s.space.step_2))
                        .text_color(color(c.diag_error))
                        .child(error),
                )
            })
            .when(self.commit.update_project, |el| {
                el.child(
                    button("commit-update", "Update Project", true, false, a).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.start_vcs_sync(SyncOperation::Update, cx);
                        }),
                    ),
                )
            })
            .when_some(blocker, |el, reason| {
                el.child(div().text_color(color(c.text_secondary)).child(reason))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(length(s.space.step_2))
                    .child(
                        div()
                            .id("commit-amend")
                            .debug_selector(|| "commit-amend".into())
                            .flex()
                            .items_center()
                            .gap(length(s.space.step_1))
                            .when(can_amend, |el| {
                                el.cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.focus_commit(Focus::Buttons, window, cx);
                                        this.toggle_commit_amend(cx);
                                    }))
                            })
                            .text_color(color(if can_amend {
                                c.text_primary
                            } else {
                                c.text_disabled
                            }))
                            .child(checkbox(
                                "commit-amend-box",
                                if model.amend { Check::On } else { Check::Off },
                                can_amend,
                                a,
                            ))
                            .child("Amend"),
                    )
                    .child(
                        button(
                            "commit-submit",
                            "Commit",
                            can_commit,
                            self.commit_focused() && self.commit.focus == Focus::Buttons,
                            a,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.focus_commit(Focus::Buttons, window, cx);
                            this.submit_commit(false, cx);
                        })),
                    )
                    .child(
                        button(
                            "commit-and-push",
                            "Commit and Push",
                            can_commit && blocker.is_none(),
                            false,
                            a,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.focus_commit(Focus::Buttons, window, cx);
                            this.submit_commit(true, cx);
                        })),
                    ),
            )
    }

    fn commit_message(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let c = &a.theme.color;
        let s = &a.scales;
        let focused = self.commit_message_focused();
        let owner = cx.entity();
        let enabled = !self.commit.model.as_ref().unwrap().busy;
        div()
            .id("commit-message")
            .debug_selector(|| "commit-message".into())
            .h(length(s.metric.commit_message_min_height))
            .flex_shrink_0()
            .overflow_hidden()
            .rounded(length(s.radius.sm))
            .border(length(s.border.hairline))
            .border_color(color(if focused {
                c.focus_ring
            } else {
                c.border_default
            }))
            .bg(color(c.surface_editor))
            .when(enabled, |el| {
                el.cursor(CursorStyle::IBeam).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, window, cx| {
                        this.focus_commit(Focus::Message, window, cx);
                        this.commit_composition();
                        this.input.line_bounds = this.commit.message_bounds;
                        if let Some(offset) =
                            this.character_index_for_point(event.position, window, cx)
                        {
                            let input = &mut this.commit.model.as_mut().unwrap().message;
                            input.select_pointer(
                                input.buffer.utf16_offset_to_byte(offset),
                                event.modifiers.shift,
                                event.click_count,
                            );
                        }
                        this.reset_caret(cx);
                        window.notify_text_input_changed(&this.focus_handle);
                        cx.stop_propagation();
                    }),
                )
            })
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        let registration = owner
                            .update(cx, |view, cx| view.paint_commit_message(bounds, window, cx));
                        if let Some((focus, bounds)) = registration {
                            window.handle_input(
                                &focus,
                                ElementInputHandler::new(bounds, owner),
                                cx,
                            );
                        }
                    },
                )
                .size_full(),
            )
    }

    fn paint_commit_message(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<(FocusHandle, Bounds<Pixels>)> {
        let model = self.commit.model.as_ref()?;
        let input = &model.message;
        let (buffer, selections) = input.visible_snapshot();
        let selection = selections.selections[0];
        let mark = input
            .composition()
            .map(|mark| mark.range.start..mark.range.start + mark.text.len());
        let focused = self.commit_message_focused();
        let a = cx.global::<ThemeAdapter>();
        let c = &a.theme.color;
        let s = &a.scales;
        let padding = length(s.space.step_2);
        let line_height = length(s.typography.ui_md.line);
        let zero = Pixels::ZERO;
        let caret_width = length(s.metric.caret_width);
        let mark_height = length(s.border.hairline);
        let placeholder_ink = color(c.text_muted);
        let selection_ink = color(c.editor_selection);
        let mark_ink = color(c.text_primary);
        let caret_ink = color(c.editor_caret);
        let caret_row = buffer.byte_to_line(selection.head);
        let row_start = buffer.line_to_byte(caret_row);
        let caret_line = crate::ime::shape_field_row(&buffer, caret_row, window, cx);
        let caret_x = caret_line.x_for_index(selection.head - row_start);
        let caret_y = line_height * caret_row as f32;
        let viewport = Bounds::new(
            bounds.origin + point(padding, padding),
            size(
                (bounds.size.width - padding * 2.).max(zero),
                (bounds.size.height - padding * 2.).max(zero),
            ),
        );
        let scroll = &mut self.commit.scroll;
        scroll.x = scroll
            .x
            .min(caret_x)
            .max(caret_x + caret_width - viewport.size.width)
            .max(zero);
        scroll.y = scroll
            .y
            .min(caret_y)
            .max(caret_y + line_height - viewport.size.height)
            .max(zero);
        let origin = viewport.origin - *scroll;
        let input_bounds = Bounds::new(origin, viewport.size);
        self.commit.message_bounds = Some(input_bounds);
        let caret = focused && self.caret_visible(cx);
        window.with_content_mask(Some(ContentMask { bounds: viewport }), |window| {
            if buffer.is_empty() && mark.is_none() {
                let placeholder = crate::ime::shape_field_text(
                    "Commit message".into(),
                    placeholder_ink,
                    window,
                    cx,
                );
                placeholder
                    .paint(origin, line_height, TextAlign::Left, None, window, cx)
                    .expect("commit message paint");
            }
            let first_row =
                (f32::from(viewport.top() - origin.y) / f32::from(line_height)).floor() as usize;
            let end_row =
                (f32::from(viewport.bottom() - origin.y) / f32::from(line_height)).ceil() as usize;
            for row in first_row..end_row.min(buffer.line_count()) {
                let start = buffer.line_to_byte(row);
                let shaped = if row == caret_row {
                    caret_line.clone()
                } else {
                    crate::ime::shape_field_row(&buffer, row, window, cx)
                };
                let end = start + shaped.text.len();
                let row_origin = origin + point(zero, line_height * row as f32);
                let paint_range = |range: std::ops::Range<usize>,
                                   y,
                                   height,
                                   ink,
                                   window: &mut Window| {
                    if range.start < range.end && range.start <= end && range.end > start {
                        let left = shaped.x_for_index(range.start.max(start) - start);
                        let right = if range.end > end {
                            shaped.width + caret_width
                        } else {
                            shaped.x_for_index(range.end - start)
                        };
                        window.paint_quad(fill(
                            Bounds::new(row_origin + point(left, y), size(right - left, height)),
                            ink,
                        ));
                    }
                };
                if focused {
                    paint_range(selection.range(), zero, line_height, selection_ink, window);
                }
                shaped
                    .paint(row_origin, line_height, TextAlign::Left, None, window, cx)
                    .expect("commit message paint");
                if let Some(mark) = &mark {
                    paint_range(
                        mark.clone(),
                        line_height - mark_height,
                        mark_height,
                        mark_ink,
                        window,
                    );
                }
                if caret && row == caret_row {
                    window.paint_quad(fill(
                        Bounds::new(
                            row_origin + point(caret_x, zero),
                            size(caret_width, line_height),
                        ),
                        caret_ink,
                    ));
                }
            }
        });
        if focused {
            self.input.line_bounds = Some(input_bounds);
            Some((self.focus_handle.clone(), input_bounds))
        } else {
            None
        }
    }
}

fn file_list_headers(rows: &[FileRow]) -> Vec<(usize, &'static str)> {
    [
        (Group::Staged, "Staged"),
        (Group::Unstaged, "Unstaged"),
        (Group::Unversioned, "Unversioned"),
        (Group::Conflicted, "Conflicted"),
    ]
    .into_iter()
    .filter_map(|(group, name)| {
        let first = rows.partition_point(|row| row.group < group);
        rows.get(first)
            .is_some_and(|row| row.group == group)
            .then_some((first, name))
    })
    .collect()
}

fn selected_index(model: &CommitModel) -> Option<usize> {
    let (group, path) = model.selected.as_ref()?;
    model
        .rows
        .iter()
        .position(|row| row.group == *group && &row.path == path)
}

pub(crate) enum Check {
    Off,
    On,
    Partial,
}

pub(crate) fn checkbox(
    id: &'static str,
    state: Check,
    enabled: bool,
    a: &ThemeAdapter,
) -> Stateful<Div> {
    let s = &a.scales;
    let colors = a
        .theme
        .color
        .checkbox_colors(!matches!(state, Check::Off), enabled);
    div()
        .id(id)
        .size(length(s.metric.commit_checkbox_size))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .text_size(length(s.typography.ui_sm.size))
        .border(length(s.border.hairline))
        .rounded(length(s.radius.xs))
        .border_color(color(colors.border))
        .when_some(colors.fill, |el, fill| el.bg(color(fill)))
        .text_color(color(colors.glyph))
        .child(match state {
            Check::Off => "",
            Check::On => "✓",
            Check::Partial => "−",
        })
}

pub(crate) fn button(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    focused: bool,
    a: &ThemeAdapter,
) -> Stateful<Div> {
    let c = &a.theme.color;
    let s = &a.scales;
    div()
        .id(id)
        .debug_selector(move || id.into())
        .h(length(s.metric.toolbar_button_height))
        .flex()
        .items_center()
        .justify_center()
        .px(length(s.space.step_2))
        .rounded(length(s.radius.sm))
        .border(length(s.border.hairline))
        .border_color(color(if focused {
            c.focus_ring
        } else {
            c.border_subtle
        }))
        .text_color(color(if enabled {
            c.text_primary
        } else {
            c.text_disabled
        }))
        .when(enabled, |el| {
            el.cursor_pointer()
                .bg(color(c.fill_selected))
                .hover(|style| style.bg(color(c.fill_hover)))
        })
        .child(label)
}

enum CommitOutcome {
    Published,
    Committed(Option<Feedback>),
}

fn head_is_on_upstream(repo: &Repository, head: &str) -> Result<bool, SyncError> {
    let Some(upstream) = repo.upstream()? else {
        return Ok(false);
    };
    let branches = repo.remote_branches()?;
    let Some(branch) = branches.iter().find(|branch| {
        format!("refs/remotes/{}/{}", branch.remote, branch.name) == upstream.tracking_ref
    }) else {
        return Ok(false);
    };
    if branch.oid == head {
        return Ok(true);
    }
    // The common unpublished case is ahead of its tracking branch.
    if repo
        .log(&LogQuery {
            refs: LogRefs::Refs(vec![head.to_owned()]),
            limit: 128,
        })?
        .rows
        .iter()
        .any(|row| row.commit.oid == branch.oid)
    {
        return Ok(false);
    }
    let limit = 256;
    let mut page = repo.log(&LogQuery {
        refs: LogRefs::Refs(vec![upstream.tracking_ref]),
        limit,
    })?;
    loop {
        if page.rows.iter().any(|row| row.commit.oid == head) {
            return Ok(true);
        }
        let Some(cursor) = page.cursor else {
            return Ok(false);
        };
        page = repo.log_more(&cursor, limit)?;
    }
}

fn push_commit(repo: &Repository, progress: &mut dyn FnMut(Progress), cancel: &Cancel) -> Feedback {
    let result = repo
        .push(&PushOptions::default(), progress, cancel)
        .or_else(|error| {
            if !matches!(error, SyncError::NoUpstream) {
                return Err(error);
            }
            let remotes = repo.remotes()?;
            let [remote] = remotes.as_slice() else {
                return Err(error);
            };
            repo.push(
                &PushOptions {
                    remote: Some(remote.clone()),
                    ..PushOptions::default()
                },
                progress,
                cancel,
            )
        });
    match result {
        Ok(report) => Feedback::pushed(report),
        Err(error) => Feedback::error(SyncOperation::Push, error, None),
    }
}

impl Foundation {
    pub(crate) fn commit_stage_context(&self) -> bool {
        self.commit_visible()
            && self.dock.focused_side(&self.focus) == Some(self.dock.side_of(ToolWindowId::Commit))
            && matches!(self.commit.focus, Focus::Files | Focus::Preview)
            && self.commit.model.as_ref().is_some_and(|model| {
                !model.busy && (self.commit.focus != Focus::Preview || model.preview.is_some())
            })
            && self
                .selected_commit_file()
                .is_some_and(|row| row.group != Group::Conflicted)
    }

    pub(crate) fn sync_commit_preview(&mut self, cx: &mut Context<Self>) {
        self.finish_commit_preview_save(cx);
        if !self.commit_visible() {
            return;
        }
        let Some(row) = self
            .selected_commit_file()
            .filter(|row| row.group != Group::Conflicted)
        else {
            self.commit.preview_request = None;
            self.commit.preview_error = None;
            return;
        };
        let epoch = self.git.marker_epoch;
        if self
            .commit
            .preview_request
            .as_ref()
            .is_some_and(|(previous, previous_epoch)| previous == &row && *previous_epoch == epoch)
        {
            return;
        }
        if self
            .commit
            .preview_request
            .as_ref()
            .is_none_or(|(previous, _)| previous != &row)
        {
            self.commit.preview_cursor = 0;
            self.commit
                .preview_scroll
                .scroll_to_item_strict(0, ScrollStrategy::Top);
        }
        if self
            .commit
            .preview_error
            .as_ref()
            .is_some_and(|(path, _)| path != &row.path)
        {
            self.commit.preview_error = None;
        }
        self.commit.preview_request = Some((row.clone(), epoch));
        self.git_read(
            {
                let row = row.clone();
                move |repo| {
                    read_preview(repo, &row).map(|file| file.map(|file| Preview::new(row, file)))
                }
            },
            move |this, result, cx| {
                if this.git.marker_epoch != epoch
                    || this.selected_commit_file().as_ref() != Some(&row)
                {
                    cx.notify();
                    return;
                }
                if let Some(model) = &mut this.commit.model {
                    match result {
                        Ok(preview) => {
                            model.set_preview(preview.map(Arc::new));
                            this.commit.preview_error = None;
                        }
                        Err(error) => {
                            model.set_preview(None);
                            this.commit.preview_error = Some((row.path, error.to_string()));
                        }
                    }
                    cx.notify();
                }
            },
            cx,
        );
    }

    fn open_commit_diff(&mut self, row: &FileRow, window: &mut Window, cx: &mut Context<Self>) {
        if row.group == Group::Conflicted {
            self.open_commit_conflict(row, window, cx);
            return;
        }
        let base = match row.group {
            Group::Staged => DiffBase::IndexVsHead,
            Group::Unstaged | Group::Unversioned => DiffBase::WorktreeVsIndex,
            Group::Conflicted => unreachable!(),
        };
        if self.open_git_diff(row.path.clone(), base, cx).is_some() {
            self.focus_editor(window, cx);
        }
    }

    pub(crate) fn stage_commit_selection(&mut self, cx: &mut Context<Self>) {
        if !self.commit_stage_context() {
            return;
        }
        let model = self.commit.model.as_ref().unwrap();
        if let Some(preview) = &model.preview
            && preview.can_stage_hunks()
        {
            let focused_hunk = (self.commit.focus == Focus::Preview)
                .then(|| preview.items.get(self.commit.preview_cursor))
                .flatten()
                .map(|item| item.hunk());
            let checked_hunk =
                (0..preview.file.hunks.len()).find(|&hunk| !model.selected_lines(hunk).is_empty());
            if let Some(hunk) = focused_hunk.or(checked_hunk) {
                let lines = model.selected_lines(hunk);
                self.stage_commit_preview(hunk, lines, cx);
                return;
            }
        }
        if let Some(row) = self.selected_commit_file() {
            self.stage_commit_file(row, cx);
        }
    }

    fn focus_preview_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_commit(Focus::Preview, window, cx);
        self.commit.preview_cursor = index;
    }

    fn commit_preview_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(model) = &mut self.commit.model else {
            return false;
        };
        let Some(preview) = &model.preview else {
            return false;
        };
        let index = self.commit.preview_cursor;
        match key {
            "up" | "down" if !preview.items.is_empty() => {
                let next = if key == "up" {
                    index.saturating_sub(1)
                } else {
                    (index + 1).min(preview.items.len() - 1)
                };
                self.focus_preview_row(next, window, cx);
                self.commit
                    .preview_scroll
                    .scroll_to_item(next, ScrollStrategy::Nearest);
            }
            "space" if !model.busy && preview.can_stage_hunks() => {
                if let Some(PreviewItem::Line { hunk, line }) = preview.items.get(index).copied()
                    && preview.rows[hunk][line].row.kind != RowKind::Context
                {
                    model.toggle_line(hunk, line);
                    cx.notify();
                }
            }
            "enter" => {
                let row = preview.row.clone();
                self.open_commit_diff(&row, window, cx);
            }
            _ => return false,
        }
        true
    }

    fn stage_commit_preview(&mut self, hunk: usize, lines: Vec<usize>, cx: &mut Context<Self>) {
        let Some(preview) = self
            .commit
            .model
            .as_ref()
            .filter(|model| !model.busy)
            .and_then(|model| model.preview.as_ref())
            .filter(|preview| preview.can_stage_hunks() && hunk < preview.file.hunks.len())
            .cloned()
        else {
            return;
        };
        let worktree = self.git.session.as_ref().unwrap().repo.worktree();
        let path = worktree.join(&preview.row.path);
        let dirty = self
            .documents
            .tabs
            .iter()
            .find(|doc| doc.dirty && doc.matches_file_path(&path))
            .map(|doc| doc.id);
        let stage = PreviewStage {
            preview,
            hunk,
            lines,
        };
        if let Some(document) = dirty {
            let started = self
                .documents
                .get(document)
                .is_some_and(|doc| doc.file.is_some())
                && self.start_save(document, false, false, cx)
                && self.dialog.is_none()
                && self
                    .documents
                    .get(document)
                    .is_some_and(|doc| doc.file.is_none());
            if started {
                self.clear_commit_error();
                self.commit.model.as_mut().unwrap().busy = true;
                self.commit.preview_save = Some(PreviewSave { document, stage });
            } else {
                self.commit.model.as_mut().unwrap().error =
                    Some("Save the selected file before staging".into());
            }
            cx.notify();
        } else {
            self.write_commit_preview(stage, cx);
        }
    }

    fn finish_commit_preview_save(&mut self, cx: &mut Context<Self>) {
        let Some(save) = &self.commit.preview_save else {
            return;
        };
        if self
            .documents
            .get(save.document)
            .is_some_and(|doc| doc.file.is_none() && doc.dirty)
        {
            return;
        }
        let save = self.commit.preview_save.take().unwrap();
        if !self
            .documents
            .get(save.document)
            .is_some_and(|doc| !doc.dirty && doc.file.is_some())
            || self.dialog.is_some()
        {
            if let Some(model) = &mut self.commit.model {
                model.busy = false;
                model.error = Some("Save the selected file before staging".into());
            }
            return;
        }
        self.write_commit_preview(save.stage, cx);
    }

    fn write_commit_preview(&mut self, stage: PreviewStage, cx: &mut Context<Self>) {
        let staged = stage.preview.row.group == Group::Staged;
        let title = match (staged, stage.lines.is_empty()) {
            (true, true) => "Unstage Hunk",
            (false, true) => "Stage Hunk",
            (true, false) => "Unstage Selected Lines",
            (false, false) => "Stage Selected Lines",
        };
        let queued = self.git_write(
            title,
            false,
            move |repo, _, _| {
                let fresh = read_preview(repo, &stage.preview.row)?.ok_or(GitError::StalePatch)?;
                let index = stage.hunk;
                if fresh.hunks.get(index) != stage.preview.file.hunks.get(index)
                    || fresh.old_path != stage.preview.file.old_path
                    || fresh.new_path != stage.preview.file.new_path
                    || !can_stage_hunks(&fresh)
                {
                    return Err(GitError::StalePatch);
                }
                match (staged, stage.lines.is_empty()) {
                    (true, true) => repo.unstage_hunk(&fresh, index),
                    (false, true) => repo.stage_hunk(&fresh, index),
                    (true, false) => repo.unstage_lines(&fresh, index, &stage.lines),
                    (false, false) => repo.stage_lines(&fresh, index, &stage.lines),
                }
            },
            |this, result, cx| this.finish_commit_staging(result, cx),
        );
        if queued {
            self.clear_commit_error();
        }
        if let Some(model) = &mut self.commit.model {
            model.busy = queued;
        }
        cx.notify();
    }

    fn commit_preview_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let c = &a.theme.color;
        let s = &a.scales;
        let focused = self.commit_focused() && self.commit.focus == Focus::Preview;
        let model = self.commit.model.as_ref().unwrap();
        let pane = div()
            .id("commit-preview")
            .debug_selector(|| "commit-preview".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h(length(s.space.step_0))
            .min_w(length(s.metric.commit_preview_min_width))
            .h_full()
            .overflow_hidden()
            .bg(color(c.surface_editor))
            .border(length(s.border.hairline))
            .border_color(color(if focused {
                c.focus_ring
            } else {
                c.border_subtle
            }));
        let Some(preview) = model.preview.clone() else {
            return pane.when_some(self.commit.preview_error.clone(), |pane, (_, error)| {
                pane.child(
                    div()
                        .p(length(s.space.step_2))
                        .text_color(color(c.text_muted))
                        .child(error),
                )
            });
        };
        let path = preview.row.path.to_string_lossy().into_owned();
        let base = match preview.row.group {
            Group::Staged => "HEAD ↔ Index",
            Group::Unstaged => "Index ↔ Working Tree",
            _ => "Unversioned",
        };
        let pane = pane.child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(length(s.space.step_2))
                .px(length(s.space.step_2))
                .h(length(s.metric.dock_tabstrip_height))
                .bg(color(c.surface_chrome))
                .child(div().flex_1().truncate().child(path))
                .child(div().text_color(color(c.text_secondary)).child(base)),
        );
        if preview.items.is_empty() {
            let text = if preview.file.binary {
                "Binary file"
            } else {
                "No text changes"
            };
            return pane.child(
                div()
                    .p(length(s.space.step_2))
                    .text_color(color(c.text_muted))
                    .child(text),
            );
        }
        let longest = preview.file.hunks.last().map_or(0, |hunk| {
            (hunk.old_start + hunk.old_lines).max(hunk.new_start + hunk.new_lines) as usize
        });
        let style = crate::diff_view::RowStyle::new(longest, a, cx);
        let can_stage = preview.can_stage_hunks();
        let ready = can_stage && !model.busy;
        let cursor = focused.then_some(self.commit.preview_cursor);
        let lines: Vec<_> = (0..preview.rows.len())
            .map(|hunk| model.selected_lines(hunk))
            .collect();
        let owner = cx.entity();
        let unstage = preview.row.group == Group::Staged;
        let rows = uniform_list(
            "commit-preview-rows",
            preview.items.len(),
            move |range, _, cx| {
                let a = cx.global::<ThemeAdapter>();
                range
                    .map(|index| {
                        let item = preview.items[index];
                        let hunk = item.hunk();
                        let focus = cursor == Some(index);
                        let stageable_line = match item {
                            PreviewItem::Line { line, .. }
                                if ready
                                    && preview.rows[hunk][line].row.kind != RowKind::Context =>
                            {
                                Some(line)
                            }
                            _ => None,
                        };
                        let hunk_box = match item {
                            PreviewItem::Hunk(_) => {
                                let hunk_data = &preview.file.hunks[hunk];
                                let label = format!(
                                    "@@ -{},{} +{},{} @@{}",
                                    hunk_data.old_start,
                                    hunk_data.old_lines,
                                    hunk_data.new_start,
                                    hunk_data.new_lines,
                                    String::from_utf8_lossy(&hunk_data.section)
                                );
                                let controls = can_stage.then(|| {
                                    let owner = owner.clone();
                                    let staged_lines = lines[hunk].clone();
                                    let whole = button(
                                        "commit-hunk-action",
                                        if unstage {
                                            "Unstage Hunk"
                                        } else {
                                            "Stage Hunk"
                                        },
                                        ready,
                                        false,
                                        a,
                                    )
                                    .h_full()
                                    .debug_selector(move || format!("commit-hunk-action-{hunk}"))
                                    .on_mouse_down(MouseButton::Left, {
                                        let owner = owner.clone();
                                        move |_, window, cx| {
                                            owner.update(cx, |view, cx| {
                                                cx.stop_propagation();
                                                view.focus_preview_row(index, window, cx);
                                                view.stage_commit_preview(hunk, Vec::new(), cx);
                                            })
                                        }
                                    });
                                    div()
                                        .flex()
                                        .h_full()
                                        .flex_shrink_0()
                                        .child(whole)
                                        .when(!staged_lines.is_empty(), |el| {
                                            el.child(
                                                button(
                                                    "commit-lines-action",
                                                    if unstage {
                                                        "Unstage Selected Lines"
                                                    } else {
                                                        "Stage Selected Lines"
                                                    },
                                                    ready,
                                                    false,
                                                    a,
                                                )
                                                .h_full()
                                                .debug_selector(move || {
                                                    format!("commit-lines-action-{hunk}")
                                                })
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    move |_, window, cx| {
                                                        owner.update(cx, |view, cx| {
                                                            cx.stop_propagation();
                                                            view.focus_preview_row(
                                                                index, window, cx,
                                                            );
                                                            view.stage_commit_preview(
                                                                hunk,
                                                                staged_lines.clone(),
                                                                cx,
                                                            );
                                                        })
                                                    },
                                                ),
                                            )
                                        })
                                        .into_any_element()
                                });
                                style.hunk_header(
                                    index,
                                    label,
                                    controls.map(crate::diff_view::Staging::Hunk),
                                )
                            }
                            PreviewItem::Line { line, .. } => {
                                let row = &preview.rows[hunk][line];
                                let stage = can_stage.then(|| {
                                    let control = if row.row.kind == RowKind::Context {
                                        div()
                                            .w(length(a.scales.metric.commit_checkbox_size))
                                            .into_any_element()
                                    } else {
                                        let state = if lines[hunk].contains(&line) {
                                            Check::On
                                        } else {
                                            Check::Off
                                        };
                                        checkbox("commit-line-checkbox", state, ready, a)
                                            .debug_selector(move || {
                                                format!("commit-line-{hunk}-{line}")
                                            })
                                            .into_any_element()
                                    };
                                    crate::diff_view::Staging::Line(control)
                                });
                                style.preview_row(
                                    index,
                                    row.row,
                                    String::from_utf8_lossy(&row.text)
                                        .trim_end_matches(['\r', '\n']),
                                    stage,
                                )
                            }
                        };
                        let owner = owner.clone();
                        div()
                            .id(("commit-preview-target", index))
                            .h(length(a.scales.typography.code_md.line))
                            .w_full()
                            .when(stageable_line.is_some(), |el| el.cursor_pointer())
                            .when(focus, |el| {
                                el.relative().child(
                                    div()
                                        .absolute()
                                        .inset(length(a.scales.space.step_0))
                                        .size_full()
                                        .border(length(a.scales.border.hairline))
                                        .border_color(color(a.theme.color.focus_ring)),
                                )
                            })
                            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                owner.update(cx, |view, cx| {
                                    cx.stop_propagation();
                                    view.focus_preview_row(index, window, cx);
                                    if let Some(line) = stageable_line
                                        && let Some(model) =
                                            view.commit.model.as_mut().filter(|model| !model.busy)
                                    {
                                        model.toggle_line(hunk, line);
                                        cx.notify();
                                    }
                                })
                            })
                            .child(hunk_box)
                    })
                    .collect()
            },
        )
        .track_scroll(&self.commit.preview_scroll)
        .size_full();
        pane.child(
            div()
                .id("commit-preview-viewport")
                .debug_selector(|| "commit-preview-viewport".into())
                .flex_1()
                .min_h(length(s.space.step_0))
                .font_family(a.code_family())
                .text_size(length(s.typography.code_md.size))
                .line_height(length(s.typography.code_md.line))
                .child(rows),
        )
    }
}

struct PreviewSave {
    document: DocumentId,
    stage: PreviewStage,
}

struct PreviewStage {
    preview: Arc<Preview>,
    hunk: usize,
    lines: Vec<usize>,
}

fn read_preview(repo: &Repository, row: &FileRow) -> Result<Option<FileDiff>, GitError> {
    let target = match row.group {
        Group::Staged => DiffTarget::IndexVsHead,
        Group::Unstaged => DiffTarget::WorktreeVsIndex,
        Group::Conflicted => return Ok(None),
        Group::Unversioned => {
            let path = repo.worktree().join(&row.path);
            let bytes = crate::diff_view::read_worktree_with(repo.worktree(), &path, |path| {
                read_preview_file(&mut File::open(path)?)
            })
            .map_err(|error| GitError::Failed {
                code: None,
                stderr: format!("Could not preview {}: {error}", row.path.display()),
            })?;
            let binary = bytes.contains(&0);
            let hunks = if binary {
                Vec::new()
            } else {
                repo.diff_buffers(&[], &bytes)?
            };
            return Ok(Some(FileDiff {
                old_path: None,
                new_path: Some(row.path.as_os_str().as_encoded_bytes().to_vec()),
                change: FileChange::Added,
                binary,
                mode_changed: false,
                header: Vec::new(),
                hunks,
            }));
        }
    };
    let bytes = row.path.as_os_str().as_encoded_bytes();
    Ok(repo
        .diff(target, Some(&row.path))?
        .into_iter()
        .find(|file| {
            file.new_path.as_deref() == Some(bytes) || file.old_path.as_deref() == Some(bytes)
        }))
}

const PREVIEW_BYTE_LIMIT: u64 = 1024 * 1024;
const BINARY_PREFIX_BYTES: u64 = 8 * 1024;

fn read_preview_file(file: &mut File) -> io::Result<Vec<u8>> {
    let too_large = || io::Error::other("File is too large to preview.");
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::other("This path is not a worktree file."));
    }
    if metadata.len() > PREVIEW_BYTE_LIMIT {
        return Err(too_large());
    }

    let mut bytes = Vec::new();
    file.take(BINARY_PREFIX_BYTES).read_to_end(&mut bytes)?;
    // Use the same NUL check as Git before reading the body.
    if bytes.contains(&0) || (bytes.len() as u64) < BINARY_PREFIX_BYTES {
        return Ok(bytes);
    }

    // Bound the read even if the file grows after the first metadata check.
    file.take(PREVIEW_BYTE_LIMIT - BINARY_PREFIX_BYTES)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 == PREVIEW_BYTE_LIMIT && file.metadata()?.len() > PREVIEW_BYTE_LIMIT {
        return Err(too_large());
    }
    Ok(bytes)
}

#[cfg(test)]
mod preview_tests {
    use std::io::{Seek as _, Write as _};

    use super::read_preview_file;

    #[test]
    fn commit_regression_untracked_preview_bounds_reads() {
        let mut large = tempfile::tempfile().unwrap();
        large.set_len(16 * 1024 * 1024).unwrap();
        let large_result = read_preview_file(&mut large);

        let mut binary = tempfile::tempfile().unwrap();
        binary.write_all(b"GIF89a\0").unwrap();
        binary.set_len(64 * 1024).unwrap();
        binary.rewind().unwrap();
        let binary_result = read_preview_file(&mut binary);

        assert_eq!(
            [
                large.stream_position().unwrap(),
                binary.stream_position().unwrap()
            ],
            [0, 8 * 1024],
            "oversize and binary files must stop before reading their bodies"
        );
        assert!(large_result.unwrap_err().to_string().contains("too large"));
        assert!(binary_result.unwrap().contains(&0));
    }
}

#[cfg(test)]
mod preview_boundary_tests {
    use std::io::{Seek as _, Write as _};

    use super::{BINARY_PREFIX_BYTES, PREVIEW_BYTE_LIMIT, read_preview_file};

    fn file(bytes: &[u8]) -> std::fs::File {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(bytes).unwrap();
        file.rewind().unwrap();
        file
    }

    #[test]
    fn untracked_preview_reads_a_file_of_exactly_the_limit() {
        let text = vec![b'a'; PREVIEW_BYTE_LIMIT as usize];
        assert_eq!(read_preview_file(&mut file(&text)).unwrap(), text);
    }

    #[test]
    fn untracked_preview_rejects_one_byte_over_the_limit_without_reading() {
        let mut over = file(&vec![b'a'; PREVIEW_BYTE_LIMIT as usize + 1]);
        let error = read_preview_file(&mut over).unwrap_err();
        assert!(error.to_string().contains("too large"), "{error}");
        assert_eq!(over.stream_position().unwrap(), 0);
    }

    #[test]
    fn untracked_preview_reads_an_empty_file() {
        assert_eq!(read_preview_file(&mut file(b"")).unwrap(), b"");
    }

    #[test]
    fn untracked_preview_stops_at_a_nul_inside_the_prefix() {
        let mut bytes = vec![b'a'; 64 * 1024];
        bytes[BINARY_PREFIX_BYTES as usize - 1] = 0;
        let mut binary = file(&bytes);
        let read = read_preview_file(&mut binary).unwrap();
        assert_eq!(read, &bytes[..BINARY_PREFIX_BYTES as usize]);
        assert_eq!(binary.stream_position().unwrap(), BINARY_PREFIX_BYTES);
    }

    #[test]
    fn untracked_preview_reads_the_body_when_the_first_nul_follows_the_prefix() {
        let mut bytes = vec![b'a'; 64 * 1024];
        bytes[BINARY_PREFIX_BYTES as usize] = 0;
        // The caller still classifies the whole read as binary.
        assert_eq!(read_preview_file(&mut file(&bytes)).unwrap(), bytes);
    }

    #[test]
    fn untracked_preview_keeps_non_utf8_text_bytes() {
        let latin1 = b"caf\xe9 cr\xe8me\n".repeat(2_000);
        let read = read_preview_file(&mut file(&latin1)).unwrap();
        assert_eq!(read, latin1);
        assert!(!read.contains(&0));
    }

    #[test]
    fn untracked_preview_names_an_oversize_file_and_diffs_non_utf8_text() {
        use crate::state::commit::{FileRow, Group};

        let fixture = crate::git_test_support::Fixture::new();
        std::fs::write(fixture.root.join("big.log"), vec![b'a'; 1024 * 1024 + 1]).unwrap();
        std::fs::write(fixture.root.join("latin.txt"), b"caf\xe9\ncr\xe8me\n").unwrap();
        let repo = fixture.open();
        let row = |path: &str| FileRow {
            path: path.into(),
            orig_path: None,
            group: Group::Unversioned,
            change: None,
        };

        let error = super::read_preview(&repo, &row("big.log"))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("Could not preview big.log") && error.contains("too large"),
            "{error}"
        );

        let latin = super::read_preview(&repo, &row("latin.txt"))
            .unwrap()
            .unwrap();
        assert!(!latin.binary);
        assert_eq!(latin.hunks.len(), 1);
    }
}
