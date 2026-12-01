//! Virtualized Git Log and the selected commit's details.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{prelude::*, *};
use tempest_git::{
    Cancel, ChangedFile, GitError, GraphRow, Head, LogFilter, LogPage, LogQuery, LogRefs,
    PathChange,
};

use crate::{
    foundation::Foundation,
    git::ReadOutcome,
    state::{
        documents::DocumentId,
        git::Repo,
        git_log::{
            DetailsModel, GraphCell, LogModel, PAGE, RefKind, date_label, graph_cell, index_of,
            ref_chips,
        },
        git_view::{RevisionPair, short_oid},
        git_window::Tab,
        menu::relative_path,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

#[derive(Default)]
pub(crate) struct Host {
    pub(crate) model: LogModel,
    pub(crate) details: DetailsModel,
    pub(crate) scroll: UniformListScrollHandle,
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

enum Response {
    Refs(Fingerprint),
    FirstPage(Fingerprint, LogPage),
    NextPage(LogPage),
}

impl Host {
    pub(crate) fn idle(&self) -> bool {
        self.read.is_none() && self.details_read.is_none()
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
                let page = repo.log_filtered(
                    &LogQuery {
                        refs: LogRefs::All,
                        limit: count,
                    },
                    &LogFilter::default(),
                    cancel,
                )?;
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
        if log.refs.is_some() && log.model.rows.is_empty() && log.model.cursor.is_none() {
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
        let selected = log.model.selected_oid();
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
                            .flex_shrink_0()
                            .items_center()
                            .gap(length(s.space.step_2))
                            .h(length(s.metric.diff_header_height))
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
                            .children((count > 0).then_some(status).flatten().map(str::to_owned)),
                    )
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
                            .into_any_element()
                    }),
            )
            .child(self.git_log_details_view(a, cx))
            .into_any_element()
    }

    fn git_log_row(&self, index: usize, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let model = &self.git.log.model;
        let s = &a.scales;
        let c = &a.theme.color;
        let row = div()
            .flex()
            .items_center()
            .w_full()
            .h(length(s.metric.tree_row_height))
            .gap(length(s.space.step_2))
            .px(length(s.space.step_2))
            .overflow_hidden();
        let Some(entry) = model.rows.get(index) else {
            return row
                .text_color(color(c.text_muted))
                .child("Loading more commits…")
                .into_any_element();
        };
        let previous = index.checked_sub(1).and_then(|index| model.rows.get(index));
        let selected = model.selected == Some(index);
        row.id(("git-log-row", index))
            .debug_selector(move || format!("git-log-row-{index}"))
            .cursor_pointer()
            .when(selected, |row| row.bg(color(c.fill_selected)))
            .when(!selected, |row| {
                row.hover(|style| style.bg(color(c.fill_hover)))
            })
            .when(model.graph, |row| row.child(graph(entry, previous, a)))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w(length(s.space.step_0))
                    .items_center()
                    .gap(length(s.space.step_1))
                    .overflow_hidden()
                    .child(div().text_ellipsis().child(entry.commit.subject.clone()))
                    .children(ref_chips(&entry.commit.refs).map(|chip| {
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
                    .child(entry.commit.author_name.clone()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(color(c.text_secondary))
                    .child(date_label(entry.commit.author_time)),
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

fn graph(entry: &GraphRow, previous: Option<&GraphRow>, a: &ThemeAdapter) -> impl IntoElement {
    let s = &a.scales;
    let c = &a.theme.color;
    let GraphCell {
        incoming,
        outgoing,
        dot,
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
                        ink(lane),
                        Pixels::ZERO,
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
