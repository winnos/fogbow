//! Virtualized Git Log and the selected commit's details.

use std::{
    path::{Component, Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use gpui::{prelude::*, *};
use tempest_git::{
    Cancel, ChangedFile, CommitSummary, GitError, GraphRow, Head, LogPage, PathChange,
};

use crate::{
    foundation::Foundation,
    git::ReadOutcome,
    owned_popup::Owned,
    popup::highlight,
    state::{
        dock::ToolWindowId,
        documents::DocumentId,
        git::Repo,
        git_log::{
            DetailsModel, Field, Filters, GraphCell, LogModel, PAGE, RefKind, branch_label,
            date_label, graph_cell, index_of, ref_chips,
        },
        git_view::{RevisionPair, short_oid},
        git_window::Tab,
        menu::relative_path,
        popup::{Effect, Item, ListState, Popup},
    },
    theme_adapter::{ThemeAdapter, color, length, shadow},
};

const FILTER_DEBOUNCE: Duration = Duration::from_millis(300);

#[derive(Default)]
pub(crate) struct Host {
    pub(crate) model: LogModel,
    pub(crate) details: DetailsModel,
    pub(crate) scroll: UniformListScrollHandle,
    pub(crate) filters: Filters,
    filter_timer: Option<(u64, u64, Task<()>)>,
    files_scroll: UniformListScrollHandle,
    refs: Option<Fingerprint>,
    read: Option<(Cancel, Request)>,
    details_read: Option<Cancel>,
    details_generation: u64,
    refresh: bool,
    reload: bool,
    visible_end: usize,
    #[cfg(test)]
    pub(crate) page_size: Option<usize>,
    #[cfg(test)]
    pub(crate) before_next_page: Option<Box<dyn FnOnce() + Send>>,
}

#[derive(Clone, Copy)]
enum Request {
    Probe,
    Reload { explicit: bool },
    More,
}

#[derive(PartialEq, Eq)]
struct Fingerprint {
    head: Head,
    refs: Vec<u8>,
}

impl Fingerprint {
    fn branches(&self) -> impl Iterator<Item = (&str, &str)> {
        self.refs.split(|byte| *byte == b'\n').filter_map(|line| {
            // for-each-ref emits the ref name, target and optional symbolic destination.
            let (reference, rest) = std::str::from_utf8(line).ok()?.split_once(' ')?;
            let (_, symbolic_target) = rest.split_once(' ')?;
            let label = branch_label(reference)?;
            (symbolic_target.is_empty() || reference.starts_with("refs/heads/"))
                .then_some((reference, label))
        })
    }
}

enum Response {
    Refs(Fingerprint),
    FirstPage(Fingerprint, LogPage),
    NextPage(LogPage),
}

impl Host {
    pub(crate) fn idle(&self) -> bool {
        self.read.is_none() && self.details_read.is_none()
    }

    #[cfg(test)]
    pub(crate) fn page_cancel(&self) -> Option<Cancel> {
        self.read.as_ref().map(|(cancel, _)| cancel.clone())
    }

    #[cfg(test)]
    pub(crate) fn filter_debouncing(&self) -> bool {
        self.filter_timer.is_some()
    }

    fn page_size(&self) -> usize {
        #[cfg(test)]
        if let Some(size) = self.page_size {
            return size;
        }
        PAGE
    }

    fn needs_more(&self, visible_end: usize) -> bool {
        #[cfg(test)]
        if let Some(size) = self.page_size {
            return self.model.needs_more_with_prefetch(visible_end, size / 4);
        }
        self.model.needs_more(visible_end)
    }

    pub(crate) fn top(&self, height: f32) -> usize {
        let state = self.scroll.0.borrow();
        state.deferred_scroll_to_item.as_ref().map_or_else(
            || (f32::from(-state.base_handle.offset().y) / height) as usize,
            |target| target.item_index,
        )
    }
}

impl Foundation {
    pub(crate) fn sync_git_log(&mut self, write_finished: bool, cx: &mut Context<Self>) {
        self.git.log.model.stale = true;
        self.git.log.reload |= write_finished;
        self.load_git_log(cx);
    }

    pub(crate) fn load_git_log(&mut self, cx: &mut Context<Self>) {
        if !self.git_tab_showing(Tab::Log) || !matches!(self.git.state.repo, Repo::Ready(_)) {
            let log = &mut self.git.log;
            if let Some((cancel, _)) = &log.read {
                cancel.cancel();
            }
            if let Some(cancel) = &log.details_read {
                cancel.cancel();
            }
            return;
        }
        self.load_git_log_details(cx);
        let power_save = self.power_save();
        let log = &mut self.git.log;
        if log.model.loading {
            if power_save
                && let Some((cancel, Request::Probe | Request::Reload { explicit: false })) =
                    &log.read
            {
                cancel.cancel();
            }
            return;
        }
        let request = if log.refresh || (log.refs.is_none() && log.model.error.is_none()) {
            Request::Reload { explicit: true }
        } else if !power_save && log.model.stale {
            if log.reload {
                Request::Reload { explicit: false }
            } else {
                Request::Probe
            }
        } else if log.needs_more(log.visible_end) {
            Request::More
        } else {
            return;
        };
        self.request_git_log(request, cx);
    }

    fn request_git_log(&mut self, request: Request, cx: &mut Context<Self>) {
        let (Repo::Ready(ready), Some(session)) = (&self.git.state.repo, &self.git.session) else {
            return;
        };
        let head = ready.head.clone();
        let repo = Arc::clone(&session.repo);
        let log = &mut self.git.log;
        let limit = log.page_size();
        let count = log.model.rows.len().max(limit);
        // The core reads one more commit to connect the last row to its successor.
        let refresh_limit = if log.refs.is_some() || log.refresh {
            limit.min(PAGE - 1)
        } else {
            limit
        };
        let (query, mut filter) = log.filters.query(refresh_limit);
        if let Some(root) = self.canonical_file_operation_root.as_ref() {
            for path in &mut filter.paths {
                *path = root.join(&*path);
            }
        }
        let cursor = if matches!(request, Request::More) {
            log.model.cursor.clone()
        } else {
            log.model.stale = false;
            if matches!(request, Request::Reload { .. }) {
                log.refresh = false;
                log.reload = false;
                log.model.error = None;
            }
            None
        };
        #[cfg(test)]
        let before_next_page = cursor
            .is_some()
            .then(|| log.before_next_page.take())
            .flatten();
        let generation = log.model.begin();
        let cancel = self.git_read_cancellable(
            move |repo, cancel| {
                if let Some(cursor) = cursor {
                    #[cfg(test)]
                    if let Some(before) = before_next_page {
                        before();
                    }
                    return repo
                        .log_more_cancellable(&cursor, limit, cancel)
                        .map(Response::NextPage);
                }
                let refs = repo.log_refs_fingerprint(cancel)?;
                let fingerprint = Fingerprint { head, refs };
                if matches!(request, Request::Probe) {
                    return Ok(Response::Refs(fingerprint));
                }
                let mut page = repo.log_filtered(&query, &filter, cancel)?;
                while let Some(cursor) = page.cursor.as_ref().filter(|_| page.rows.len() < count) {
                    let remaining = count - page.rows.len();
                    let next =
                        repo.log_more_cancellable(cursor, refresh_limit.min(remaining), cancel)?;
                    page.rows.extend(next.rows);
                    page.cursor = next.cursor;
                }
                Ok(Response::FirstPage(fingerprint, page))
            },
            move |this, outcome, cx| {
                if this
                    .git
                    .session
                    .as_ref()
                    .is_some_and(|session| Arc::ptr_eq(&session.repo, &repo))
                {
                    this.finish_git_log(generation, request, outcome, cx);
                }
            },
            cx,
        );
        self.git.log.read = cancel.map(|cancel| (cancel, request));
    }

    fn finish_git_log(
        &mut self,
        generation: u64,
        request: Request,
        outcome: ReadOutcome<Result<Response, GitError>>,
        cx: &mut Context<Self>,
    ) {
        let height = cx.global::<ThemeAdapter>().scales.metric.tree_row_height;
        let log = &mut self.git.log;
        if generation != log.model.generation {
            return;
        }
        log.read = None;
        log.model.loading = false;
        let mut branches_changed = false;
        match outcome {
            ReadOutcome::Done(Ok(Response::Refs(refs))) => {
                if log.refs.as_ref() != Some(&refs) {
                    log.model.stale = true;
                    log.reload = true;
                }
            }
            ReadOutcome::Done(Ok(Response::FirstPage(refs, page))) => {
                let top = log
                    .model
                    .rows
                    .get(log.top(height))
                    .map(|row| row.commit.oid.clone());
                branches_changed = log.refs.as_ref() != Some(&refs);
                log.refs = Some(refs);
                let revealed_pending = self.adopt_git_log(generation, page, true);
                let log = &self.git.log;
                if !revealed_pending
                    && let Some(top) = top
                    && let Some(index) = index_of(&log.model.rows, &top)
                {
                    log.scroll.scroll_to_item_strict(index, ScrollStrategy::Top);
                }
            }
            ReadOutcome::Done(Ok(Response::NextPage(page))) => {
                self.adopt_git_log(generation, page, false);
            }
            ReadOutcome::Done(Err(error)) => {
                branches_changed = log.refs.is_none();
                log.model.error = Some(format!("Could not read Git Log: {error}"));
            }
            ReadOutcome::Dropped | ReadOutcome::Cancelled => match request {
                Request::Probe => log.model.stale = true,
                Request::Reload { explicit } => {
                    log.refresh |= explicit;
                    log.model.stale = true;
                    log.reload = true;
                }
                Request::More => {}
            },
        }
        self.load_git_log(cx);
        if branches_changed && matches!(self.owned_popup(), Some(Owned::LogFilter(Field::Branch))) {
            let items = self.log_branch_items();
            self.popup.as_mut().unwrap().state.set_items(items);
        }
        cx.notify();
    }

    pub(crate) fn adopt_git_log(&mut self, generation: u64, page: LogPage, replace: bool) -> bool {
        let log = &mut self.git.log;
        let pending = log.model.pending.clone();
        if !log.model.adopt(generation, page, replace) {
            return false;
        }
        if pending
            .as_deref()
            .is_some_and(|oid| log.model.selected_oid() == Some(oid))
            && let Some(index) = log.model.selected
        {
            log.scroll.scroll_to_item(index, ScrollStrategy::Center);
            return true;
        }
        false
    }

    pub(crate) fn select_git_log_commit(&mut self, oid: String, cx: &mut Context<Self>) {
        let log = &mut self.git.log;
        if log.refs.is_some()
            && log.model.rows.is_empty()
            && log.model.cursor.is_none()
            && !log.model.loading
            && !log.refresh
        {
            return;
        }
        log.model.select_when_loaded(oid.clone());
        if log.model.selected_oid() == Some(&oid)
            && let Some(index) = log.model.selected
        {
            log.scroll.scroll_to_item(index, ScrollStrategy::Center);
        }
        self.load_git_log(cx);
        cx.notify();
    }

    fn select_git_log_row(&mut self, index: usize, cx: &mut Context<Self>) {
        let model = &mut self.git.log.model;
        if index < model.rows.len() {
            model.selected = Some(index);
            model.pending = None;
            self.load_git_log_details(cx);
            cx.notify();
        }
    }

    fn load_git_log_details(&mut self, cx: &mut Context<Self>) {
        let log = &mut self.git.log;
        let selected = log
            .model
            .pending
            .as_deref()
            .or_else(|| log.model.selected_oid());
        if log.details.oid.as_deref() != selected {
            if let Some(cancel) = log.details_read.take() {
                cancel.cancel();
            }
            log.details_generation += 1;
            log.details = DetailsModel {
                oid: selected.map(str::to_owned),
                ..Default::default()
            };
            log.files_scroll = Default::default();
        }
        let Some(oid) = log
            .details
            .oid
            .clone()
            .filter(|_| log.details.content.is_none() && log.details_read.is_none())
        else {
            return;
        };
        let Some(session) = &self.git.session else {
            return;
        };
        let repo = Arc::clone(&session.repo);
        let generation = log.details_generation;
        self.git.log.details_read = self.git_read_cancellable(
            move |repo, cancel| repo.commit_details(&oid, cancel),
            move |this, outcome, cx| {
                if !this
                    .git
                    .session
                    .as_ref()
                    .is_some_and(|session| Arc::ptr_eq(&session.repo, &repo))
                    || this.git.log.details_generation != generation
                {
                    return;
                }
                let log = &mut this.git.log;
                log.details_read = None;
                if let ReadOutcome::Done(result) = outcome {
                    log.details.content =
                        Some(result.map_err(|error| format!("Could not read commit: {error}")));
                }
                this.load_git_log(cx);
                cx.notify();
            },
            cx,
        );
    }

    pub(crate) fn open_revision_diff(
        &mut self,
        file: &ChangedFile,
        cx: &mut Context<Self>,
    ) -> Option<DocumentId> {
        let pair = RevisionPair {
            left: file.left.as_ref().map(|oid| {
                (
                    oid.clone(),
                    file.previous_path.as_ref().unwrap_or(&file.path).clone(),
                )
            }),
            right: (file.right.clone(), file.path.clone()),
        };
        self.open_revision_pair(pair, cx)
    }

    pub(crate) fn git_log_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.git_window_focused()
            || !self.git_tab_showing(Tab::Log)
            || event.keystroke.modifiers != Modifiers::default()
        {
            return false;
        }
        let log = &self.git.log;
        if event.keystroke.key == "enter" {
            let file = log
                .details
                .selected_file
                .and_then(|index| match &log.details.content {
                    Some(Ok(details)) => details.files.get(index).cloned(),
                    _ => None,
                });
            if let Some(file) = file {
                self.focus_editor(window, cx);
                return self.open_revision_diff(&file, cx).is_some();
            }
        }
        let count = f32::from(log.scroll.0.borrow().base_handle.bounds().size.height)
            / cx.global::<ThemeAdapter>().scales.metric.tree_row_height;
        let Some(index) = log.model.key(&event.keystroke.key, (count as usize).max(1)) else {
            return false;
        };
        log.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        self.select_git_log_row(index, cx);
        true
    }

    pub(crate) fn git_display_path(&self, worktree: &Path, path: &Path) -> PathBuf {
        let absolute = worktree.join(path);
        let relative = self
            .canonical_file_operation_root
            .as_ref()
            .and_then(|root| relative_path(root, &absolute));
        relative.unwrap_or_else(|| path.strip_prefix(worktree).unwrap_or(path).to_owned())
    }

    pub(crate) fn git_log_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let log = &self.git.log;
        let s = &a.scales;
        let c = &a.theme.color;
        let count = log.model.rows.len();
        let more = matches!(log.read, Some((_, Request::More)));
        let list = uniform_list(
            "git-log-list",
            count + usize::from(more),
            cx.processor(|this, range: std::ops::Range<usize>, window, cx| {
                if this.git.log.needs_more(range.end) {
                    let visible_end = range.end;
                    let owner = cx.entity().downgrade();
                    window.defer(cx, move |_, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            this.git.log.visible_end = visible_end;
                            this.load_git_log(cx);
                            cx.notify();
                        });
                    });
                }
                let a = cx.global::<ThemeAdapter>();
                range.map(|index| this.git_log_row(index, a, cx)).collect()
            }),
        )
        .size_full()
        .track_scroll(&log.scroll);
        let status = log.model.error.as_deref().or_else(|| {
            (count == 0).then_some(if log.model.loading {
                "Loading commits…"
            } else if log.filters != Filters::default() {
                "No commits match the filters"
            } else {
                "No commits yet"
            })
        });
        div()
            .id("git-log")
            .debug_selector(|| "git-log".into())
            .flex()
            .flex_1()
            .min_h(length(s.space.step_0))
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(length(s.space.step_0))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .flex_shrink_0()
                            .items_center()
                            .gap(length(s.space.step_2))
                            .min_h(length(s.metric.diff_header_height))
                            .px(length(s.space.step_2))
                            .border_b(length(s.border.hairline))
                            .border_color(color(c.border_subtle))
                            .child(
                                div()
                                    .id("git-log-refresh")
                                    .debug_selector(|| "git-log-refresh".into())
                                    .px(length(s.space.step_2))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(color(c.fill_hover)))
                                    .child("Refresh")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.git.log.refresh = true;
                                        this.load_git_log(cx);
                                        cx.notify();
                                    })),
                            )
                            .children(
                                Field::ALL.map(|field| self.git_log_filter_button(field, a, cx)),
                            )
                            .children((count > 0).then_some(status).flatten().map(str::to_owned)),
                    )
                    .children(self.git_log_filter_chips(a, cx))
                    .child(if count == 0 {
                        let status = status.unwrap_or("No commits yet").to_owned();
                        div()
                            .debug_selector({
                                let status = status.clone();
                                move || format!("git-empty-{status}")
                            })
                            .flex()
                            .flex_1()
                            .items_center()
                            .justify_center()
                            .text_color(color(c.text_muted))
                            .child(status)
                            .into_any_element()
                    } else {
                        div()
                            .flex_1()
                            .min_h(length(s.space.step_0))
                            .child(list)
                            .children(self.perf_git_log_paint(count))
                            .into_any_element()
                    }),
            )
            .child(self.git_log_details_view(a, cx))
            .into_any_element()
    }

    fn git_log_row(&self, index: usize, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let model = &self.git.log.model;
        let c = &a.theme.color;
        let row = git_commit_row(a);
        let Some(entry) = model.rows.get(index) else {
            return row
                .text_color(color(c.text_muted))
                .child("Loading more commits…")
                .into_any_element();
        };
        let previous = index.checked_sub(1).and_then(|index| model.rows.get(index));
        let selected = model.selected == Some(index);
        let row = row
            .id(("git-log-row", index))
            .debug_selector(move || format!("git-log-row-{index}"))
            .cursor_pointer()
            .when(selected, |row| row.bg(color(c.fill_selected)))
            .when(!selected, |row| {
                row.hover(|style| style.bg(color(c.fill_hover)))
            })
            .when(model.graph, |row| row.child(graph(entry, previous, a)));
        git_commit_cells(
            row,
            &entry.commit,
            div().debug_selector(move || format!("git-log-subject-{index}")),
            a,
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            this.focus_tool_window(crate::state::dock::ToolWindowId::Git, window, cx);
            this.select_git_log_row(index, cx);
        }))
        .into_any_element()
    }

    fn git_log_details_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> impl IntoElement {
        let s = &a.scales;
        let c = &a.theme.color;
        let details = &self.git.log.details;
        let pane = div()
            .id("git-log-details")
            .debug_selector(|| "git-log-details".into())
            .w(length(s.metric.commit_list_width))
            .max_w(relative(0.45))
            .flex()
            .flex_col()
            .min_w(length(s.space.step_0))
            .border_l(length(s.border.hairline))
            .border_color(color(c.border_subtle))
            .overflow_hidden();
        let content = match &details.content {
            Some(Ok(content)) => content,
            other => {
                let message = match other {
                    Some(Err(error)) => error.as_str(),
                    _ if details.oid.is_some() => "Loading commit…",
                    _ => "Select a commit",
                };
                return pane
                    .p(length(s.space.step_2))
                    .text_color(color(c.text_muted))
                    .child(message.to_owned());
            }
        };
        let files = uniform_list(
            "git-log-files-list",
            content.files.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                let Some(Ok(contents)) = &this.git.log.details.content else {
                    return Vec::new();
                };
                range
                    .filter_map(|index| {
                        let file = contents.files.get(index)?;
                        Some(this.git_log_file_row(index, file, cx.global::<ThemeAdapter>(), cx))
                    })
                    .collect()
            }),
        )
        .size_full()
        .track_scroll(&self.git.log.files_scroll);
        pane.child(
            div()
                .id("git-log-message")
                .debug_selector(|| "git-log-message".into())
                .flex()
                .flex_col()
                .flex_shrink_0()
                .max_h(relative(0.5))
                .overflow_y_scroll()
                .gap(length(s.space.step_1))
                .p(length(s.space.step_2))
                .border_b(length(s.border.hairline))
                .border_color(color(c.border_subtle))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(content.summary.subject.clone()),
                )
                .when(!content.body.is_empty(), |el| {
                    el.child(content.body.clone())
                })
                .child(
                    div()
                        .text_color(color(c.text_secondary))
                        .text_size(length(s.typography.ui_sm.size))
                        .child(format!(
                            "{} · {} · {}",
                            short_oid(&content.summary.oid),
                            content.summary.author_name,
                            date_label(content.summary.author_time)
                        )),
                ),
        )
        .child(if content.files.is_empty() {
            div()
                .p(length(s.space.step_2))
                .text_color(color(c.text_muted))
                .child("No changed files")
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_h(length(s.space.step_0))
                .child(files)
                .into_any_element()
        })
    }

    fn git_log_file_row(
        &self,
        index: usize,
        file: &ChangedFile,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> AnyElement {
        let s = &a.scales;
        let c = &a.theme.color;
        let selected = self.git.log.details.selected_file == Some(index);
        let path = match &self.git.state.repo {
            Repo::Ready(ready) => self.git_display_path(&ready.worktree, &file.path),
            _ => file.path.clone(),
        };
        let name = path.to_string_lossy().into_owned();
        let (symbol, ink) = match file.change {
            PathChange::Added => ("A", c.git_added),
            PathChange::Deleted => ("D", c.git_deleted),
            PathChange::Renamed => ("R", c.git_modified),
            PathChange::Copied => ("C", c.git_modified),
            PathChange::Modified => ("M", c.git_modified),
        };
        div()
            .id(("git-log-file", index))
            .debug_selector(move || format!("git-log-file-{index}:{name}"))
            .flex()
            .items_center()
            .w_full()
            .h(length(s.metric.tree_row_height))
            .gap(length(s.space.step_2))
            .px(length(s.space.step_2))
            .cursor_pointer()
            .when(selected, |row| row.bg(color(c.fill_selected)))
            .when(!selected, |row| {
                row.hover(|style| style.bg(color(c.fill_hover)))
            })
            .child(div().text_color(color(ink)).child(symbol))
            .child(
                div()
                    .text_ellipsis()
                    .child(path.to_string_lossy().into_owned()),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                let Some(Ok(details)) = &this.git.log.details.content else {
                    return;
                };
                let Some(file) = details.files.get(index) else {
                    return;
                };
                this.git.log.details.selected_file = Some(index);
                if event.click_count() == 2 {
                    let file = file.clone();
                    this.focus_editor(window, cx);
                    this.open_revision_diff(&file, cx);
                } else {
                    this.focus_tool_window(crate::state::dock::ToolWindowId::Git, window, cx);
                }
                cx.notify();
            }))
            .into_any_element()
    }
}

pub(crate) fn git_commit_row(a: &ThemeAdapter) -> Div {
    let s = &a.scales;
    div()
        .flex()
        .items_center()
        .w_full()
        .h(length(s.metric.tree_row_height))
        .gap(length(s.space.step_2))
        .px(length(s.space.step_2))
        .overflow_hidden()
}

pub(crate) fn git_commit_cells(
    row: Stateful<Div>,
    commit: &CommitSummary,
    subject: Div,
    a: &ThemeAdapter,
) -> Stateful<Div> {
    let s = &a.scales;
    let c = &a.theme.color;
    row.child(
        div()
            .flex()
            .flex_1()
            .min_w(length(s.space.step_0))
            .items_center()
            .gap(length(s.space.step_1))
            .overflow_hidden()
            .child(subject.text_ellipsis().child(commit.subject.clone()))
            .children(ref_chips(&commit.refs).map(|chip| {
                let ink = match chip.kind {
                    RefKind::Head => c.git_ref_head,
                    RefKind::Branch => c.git_ref_branch,
                    RefKind::Remote => c.git_ref_remote,
                    RefKind::Tag => c.git_ref_tag,
                };
                div()
                    .flex_shrink_0()
                    .px(length(s.space.step_1))
                    .rounded(length(s.radius.sm))
                    .bg(color(c.surface_chrome))
                    .text_size(length(s.typography.ui_sm.size))
                    .text_color(color(ink))
                    .child(chip.label.to_owned())
            })),
    )
    .child(
        div()
            .text_ellipsis()
            .max_w(length(s.metric.commit_list_width / 2.))
            .text_color(color(c.text_secondary))
            .child(commit.author_name.clone()),
    )
    .child(
        div()
            .flex_shrink_0()
            .text_color(color(c.text_secondary))
            .child(date_label(commit.author_time)),
    )
}

impl Foundation {
    pub(crate) fn apply_log_filters(&mut self, filters: Filters, cx: &mut Context<Self>) {
        let log = &mut self.git.log;
        if filters == log.filters {
            return;
        }
        if let Some((cancel, _)) = log.read.take() {
            cancel.cancel();
        }
        log.model = LogModel {
            graph: filters.shows_graph(),
            generation: log.model.generation + 1,
            ..Default::default()
        };
        log.filters = filters;
        log.scroll = Default::default();
        log.visible_end = 0;
        log.refresh = true;
        self.load_git_log(cx);
        cx.notify();
    }

    fn log_branch_items(&self) -> Vec<Item> {
        self.git
            .log
            .refs
            .iter()
            .flat_map(Fingerprint::branches)
            .map(|(_, label)| Item {
                text: label.to_owned(),
                enabled: true,
            })
            .collect()
    }

    pub(crate) fn open_log_filter(
        &mut self,
        field: Field,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.git.log.filter_timer = None;
        let state = if field == Field::Branch {
            let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
            if self.git.log.refs.is_none() && self.git.log.model.loading {
                Popup::indexing(max)
            } else {
                Popup::new(self.log_branch_items(), max)
            }
        } else {
            Popup::input_only()
        };
        self.open_owned_popup(Owned::LogFilter(field), state, window, cx);
        if field != Field::Branch
            && let Some(value) = self.git.log.filters.value(field)
        {
            let input = self.line_input.as_mut().unwrap();
            input.buffer = tempest_text::Buffer::new(value);
            input.selections = tempest_text::SelectionSet::caret(input.buffer.len_bytes());
        }
    }

    fn log_filter_draft(&self, field: Field) -> Option<Filters> {
        let input = self.line_input.as_ref()?;
        if input.composition().is_some() {
            return None;
        }
        let value = input.text();
        let mut filters = self.git.log.filters.clone();
        if value.is_empty() {
            filters.clear(field);
        } else {
            match field {
                Field::Branch => return None,
                Field::Author => filters.author = Some(value),
                Field::Path => {
                    let path = PathBuf::from(value);
                    if path
                        .components()
                        .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
                    {
                        return None;
                    }
                    filters.path = Some(path);
                }
                Field::Text => filters.text = Some(value),
            }
        }
        Some(filters)
    }

    pub(crate) fn sync_log_filter(&mut self, cx: &mut Context<Self>) {
        let Some(&Owned::LogFilter(field)) = self.owned_popup() else {
            return;
        };
        if field == Field::Branch {
            let popup = self.popup.as_mut().unwrap();
            let text = self.line_input.as_ref().unwrap().text();
            if popup.state.query() != text {
                popup.state.filter(&text);
                if !popup.state.filtered.is_empty() {
                    popup.scroll.scroll_to_item(0, ScrollStrategy::Top);
                }
            }
            return;
        }
        let generation = self.popup_generation;
        let Some(filters) = self
            .log_filter_draft(field)
            .filter(|draft| *draft != self.git.log.filters)
        else {
            self.git.log.filter_timer = None;
            return;
        };
        let revision = self.line_input.as_ref().unwrap().revision;
        if self
            .git
            .log
            .filter_timer
            .as_ref()
            .is_some_and(|(popup, input, _)| *popup == generation && *input == revision)
        {
            return;
        }
        let timer = cx.background_executor().timer(FILTER_DEBOUNCE);
        let task = cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| {
                this.git.log.filter_timer = None;
                if this.popup_generation == generation
                    && this.git_tab_showing(Tab::Log)
                    && this.line_input.as_ref().is_some_and(|input| {
                        input.revision == revision && input.composition().is_none()
                    })
                {
                    this.apply_log_filters(filters, cx);
                }
            });
        });
        self.git.log.filter_timer = Some((generation, revision, task));
    }

    pub(crate) fn log_filter_key(
        &mut self,
        field: Field,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if key == "escape" {
            self.close_log_filter(window, cx);
            return true;
        }
        if field != Field::Branch {
            if key == "enter" {
                if let Some(filters) = self.log_filter_draft(field) {
                    self.apply_log_filters(filters, cx);
                    self.close_log_filter(window, cx);
                }
                return true;
            }
            return false;
        }
        if !matches!(key, "up" | "down" | "pageup" | "pagedown" | "enter" | "tab") {
            return false;
        }
        self.sync_log_filter(cx);
        let popup = self.popup.as_mut().unwrap();
        match popup.state.key(key) {
            Effect::Move => popup
                .scroll
                .scroll_to_item(popup.state.selected.unwrap(), ScrollStrategy::Nearest),
            Effect::Accept(index) => self.choose_log_branch(index, window, cx),
            Effect::Close | Effect::None => {}
        }
        cx.notify();
        true
    }

    fn choose_log_branch(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((reference, _)) = self
            .git
            .log
            .refs
            .as_ref()
            .and_then(|refs| refs.branches().nth(index))
        {
            let mut filters = self.git.log.filters.clone();
            filters.branch = Some(reference.to_owned());
            self.apply_log_filters(filters, cx);
            self.close_log_filter(window, cx);
        }
    }

    fn close_log_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.git.log.filter_timer = None;
        self.diff.owned_popup = None;
        self.close_popup(window, cx);
        if self.git_tab_showing(Tab::Log) {
            self.focus_tool_window(ToolWindowId::Git, window, cx);
        }
    }

    fn git_log_filter_button(
        &self,
        field: Field,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let s = &a.scales;
        let c = &a.theme.color;
        div()
            .id(("git-log-filter", field as usize))
            .debug_selector(move || format!("git-log-filter-{}", field.label()))
            .flex()
            .items_center()
            .gap(length(s.space.step_1))
            .h(length(s.metric.toolbar_widget_height))
            .px(length(s.space.step_2))
            .rounded(length(s.radius.sm))
            .border(length(s.border.hairline))
            .border_color(color(c.border_default))
            .cursor_pointer()
            .hover(|style| style.bg(color(c.fill_hover)))
            .child(field.label())
            .child(
                svg()
                    .path("icons/chevron-down.svg")
                    .debug_selector(move || format!("git-log-filter-chevron-{}", field.label()))
                    .size(length(s.metric.menu_chevron_size))
                    .flex_shrink_0()
                    .text_color(color(c.text_secondary)),
            )
            .on_click(
                cx.listener(move |this, _, window, cx| this.open_log_filter(field, window, cx)),
            )
    }

    fn git_log_filter_chips(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Option<Div> {
        let chips = self.git.log.filters.chips();
        let s = &a.scales;
        let c = &a.theme.color;
        (!chips.is_empty()).then(|| {
            div()
                .flex()
                .flex_wrap()
                .gap(length(s.space.step_1))
                .p(length(s.space.step_2))
                .children(chips.into_iter().map(|(field, value)| {
                    div()
                        .flex()
                        .items_center()
                        .gap(length(s.space.step_1))
                        .max_w_full()
                        .px(length(s.space.step_1))
                        .rounded(length(s.radius.sm))
                        .bg(color(c.surface_chrome))
                        .text_size(length(s.typography.ui_sm.size))
                        .child(
                            div()
                                .text_ellipsis()
                                .child(format!("{}: {value}", field.label())),
                        )
                        .child(
                            div()
                                .id(("git-log-clear", field as usize))
                                .debug_selector(move || format!("git-log-clear-{}", field.label()))
                                .flex_shrink_0()
                                .px(length(s.space.step_1))
                                .cursor_pointer()
                                .hover(|style| style.bg(color(c.fill_hover)))
                                .child("×")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let mut filters = this.git.log.filters.clone();
                                    filters.clear(field);
                                    this.apply_log_filters(filters, cx);
                                })),
                        )
                }))
        })
    }

    pub(crate) fn render_log_filter(
        &self,
        field: Field,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let popup = self.popup.as_ref().unwrap();
        let s = &a.scales;
        let c = &a.theme.color;
        let ring = a.theme.shadow.popover.ring;
        let size = window.viewport_size();
        let width = length(s.metric.picker_width).min(size.width);
        let placeholder = match field {
            Field::Branch => "Find a branch",
            Field::Author => "Filter by author name or email",
            Field::Path => "Enter a project-relative path",
            Field::Text => "Filter by commit message",
        };
        let status = if field == Field::Branch {
            match popup.state.state() {
                ListState::Indexing => Some("Loading branches…"),
                ListState::NoResults => Some("No matching branches"),
                ListState::Results => None,
            }
        } else if field == Field::Path
            && self.input_composition().is_none()
            && self.log_filter_draft(field).is_none()
        {
            Some("Enter a project-relative path")
        } else {
            None
        };
        let count = popup.state.filtered.len();
        let panel = div()
            .id("git-log-filter-popup")
            .debug_selector(|| "git-log-filter-popup".into())
            .absolute()
            .left((size.width - width) / 2.)
            .top(length(
                (f32::from(size.height) * s.metric.picker_top_fraction).round(),
            ))
            .w(width)
            .rounded(length(s.radius.md))
            .bg(color(c.surface_raised))
            .shadow(shadow(a.theme.shadow.popover))
            .border(length(ring.width))
            .border_color(color(ring.color))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .relative()
                    .h(length(s.metric.picker_input_height))
                    .overflow_hidden()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.query_pointer(
                                event.position,
                                event.modifiers.shift,
                                event.click_count,
                                window,
                                cx,
                            );
                            this.popup.as_mut().unwrap().query_dragging = true;
                        }),
                    )
                    .child(self.owned_popup_query(placeholder, false, cx)),
            )
            .children(status.map(|text| {
                div()
                    .px(length(s.metric.menu_row_padding_x))
                    .py(length(s.space.step_1))
                    .text_color(color(c.text_muted))
                    .child(text)
            }))
            .children((count > 0).then(|| {
                let visible = count.min(s.metric.picker_max_rows as usize);
                uniform_list(
                    "git-log-branches",
                    count,
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        range.map(|row| this.git_log_branch_row(row, cx)).collect()
                    }),
                )
                .track_scroll(&popup.scroll)
                .h(length(visible as f32 * s.metric.picker_row_height))
            }));
        div()
            .absolute()
            .size_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.close_log_filter(window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.close_log_filter(window, cx);
                }),
            )
            .child(panel)
            .into_any_element()
    }

    fn git_log_branch_row(&self, row: usize, cx: &Context<Self>) -> Stateful<Div> {
        let a = cx.global::<ThemeAdapter>();
        let s = &a.scales;
        let c = &a.theme.color;
        let state = &self.popup.as_ref().unwrap().state;
        let matched = &state.filtered[row];
        let index = matched.index;
        div()
            .id(("git-log-branch", row))
            .w_full()
            .h(length(s.metric.picker_row_height))
            .px(length(s.metric.menu_row_padding_x))
            .flex()
            .items_center()
            .cursor_pointer()
            .hover(|el| el.bg(color(c.fill_hover)))
            .when(state.selected == Some(row), |el| {
                el.bg(color(c.fill_selected))
            })
            .child(div().text_ellipsis().child(highlight(
                &state.items[index].text,
                &matched.matched.positions,
                true,
                a,
            )))
            .on_click(
                cx.listener(move |this, _, window, cx| this.choose_log_branch(index, window, cx)),
            )
    }
}

fn graph(entry: &GraphRow, previous: Option<&GraphRow>, a: &ThemeAdapter) -> impl IntoElement {
    let s = &a.scales;
    let c = &a.theme.color;
    let GraphCell {
        incoming,
        outgoing,
        dot,
        overflow,
        width,
    } = graph_cell(previous, entry, s.metric.git_log_lane_cap as u16);
    let spacing = length(s.metric.git_log_lane_width);
    let stroke = length(s.border.hairline);
    let radius = length(s.metric.git_log_dot_radius);
    let palette = [
        c.git_graph_lane_1,
        c.git_graph_lane_2,
        c.git_graph_lane_3,
        c.git_graph_lane_4,
        c.git_graph_lane_5,
        c.git_graph_lane_6,
    ]
    .map(color);
    let dot_fill = color(c.surface_chrome);
    let ink = move |lane: u16| palette[usize::from(lane) % palette.len()];
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let centre_y = bounds.center().y;
            let at = |lane: f32, y| point(bounds.left() + spacing * (lane + 0.5), y);
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                for (edges, boundary_y) in [(incoming, bounds.top()), (outgoing, bounds.bottom())] {
                    for edge in edges {
                        let mut path = PathBuilder::stroke(stroke);
                        path.move_to(at(f32::from(edge.centre), centre_y));
                        path.line_to(at(edge.boundary, boundary_y));
                        if let Ok(path) = path.build() {
                            window.paint_path(path, ink(edge.color_lane));
                        }
                    }
                }
                if let Some(lane) = dot {
                    let center = at(f32::from(lane), centre_y);
                    let diameter = radius * 2.;
                    window.paint_quad(quad(
                        Bounds::centered_at(center, size(diameter, diameter)),
                        radius,
                        if overflow { dot_fill } else { ink(lane) },
                        if overflow { stroke } else { Pixels::ZERO },
                        ink(lane),
                        BorderStyle::Solid,
                    ));
                }
            });
        },
    )
    .flex_shrink_0()
    .w(spacing * f32::from(width))
    .h_full()
}
