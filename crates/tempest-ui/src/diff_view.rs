//! Virtualized editor tabs for Git comparisons.

use std::{
    cell::Cell,
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gpui::{
    AnyElement, Bounds, Context, Div, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Pixels, Point, ScrollStrategy, SharedString, Size, Stateful,
    StatefulInteractiveElement as _, Styled as _, Task, UniformListScrollHandle, canvas, div,
    point, prelude::FluentBuilder as _, uniform_list,
};
use gpui_component::scroll::{Scrollbar, ScrollbarHandle, ScrollbarMode};
use tempest_git::{Cancel, Repository, Revision};
use tempest_text::Buffer;

use crate::{
    actions,
    foundation::Foundation,
    git::ReadOutcome,
    state::{
        actions::{ActionContext, ActionId},
        diff_view::{Row, RowKind, anchor},
        documents::DocumentId,
        git::Repo,
        git_view::{
            DiffBase, DiffMode, DiffRows, DiffTab, DiffText, GitView, RevisionKey, RevisionPair,
            Rows,
        },
    },
    theme_adapter::{ThemeAdapter, color, length, no_fill},
};

#[derive(Default)]
pub(crate) struct Host {
    tabs: HashMap<DocumentId, TabUi>,
    filters: HashMap<PathBuf, bool>,
    pub(crate) local_history: crate::local_history::Host,
    pub(crate) owned_popup: Option<(u64, crate::owned_popup::Owned)>,
    revisions: Vec<Arc<RevisionPair>>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Request {
    epoch: u64,
    source: Option<(DocumentId, u64)>,
}

#[derive(Default)]
pub(crate) struct TabUi {
    request: Option<Request>,
    task: Option<Task<()>>,
    pub(crate) scroll: UniformListScrollHandle,
    horizontal: Rc<Cell<Pixels>>,
    change: Option<usize>,
    pub(crate) perf: bool,
    #[cfg(test)]
    pub(crate) shaped: Rc<std::cell::RefCell<std::collections::BTreeSet<usize>>>,
    pub(crate) history: local_history_view::HistoryUi,
    revision_read: Option<Cancel>,
    agent_chat_id: Option<String>,
}

impl Host {
    fn revision_key(&mut self, pair: RevisionPair) -> RevisionKey {
        if let Some(index) = self.revisions.iter().position(|stored| **stored == pair) {
            return RevisionKey(index);
        }
        let key = RevisionKey(self.revisions.len());
        self.revisions.push(Arc::new(pair));
        key
    }
}

impl Drop for TabUi {
    fn drop(&mut self) {
        if let Some(read) = &self.revision_read {
            read.cancel();
        }
    }
}

impl TabUi {
    fn top(&self, height: f32) -> usize {
        let state = self.scroll.0.borrow();
        state.deferred_scroll_to_item.as_ref().map_or_else(
            || (f32::from(-state.base_handle.offset().y) / height) as usize,
            |target| target.item_index,
        )
    }

    fn reveal(&self, index: usize) {
        self.scroll
            .scroll_to_item_strict(index, ScrollStrategy::Top);
    }

    fn selected_change(&self, rows: &Rows, height: f32) -> Option<usize> {
        let state = self.scroll.0.borrow();
        let base = &state.base_handle;
        self.change.filter(|&change| {
            rows.changes.get(change).is_some_and(|&row| {
                if let Some(target) = &state.deferred_scroll_to_item {
                    target.item_index == row
                } else {
                    let target = length(row as f32 * height).min(base.max_offset().y);
                    -base.offset().y == target
                }
            })
        })
    }
}

#[derive(Clone)]
struct SharedHorizontal {
    list: UniformListScrollHandle,
    offset: Rc<Cell<Pixels>>,
    text_width: Pixels,
    numbers_width: Pixels,
    split: bool,
}

impl SharedHorizontal {
    fn max(&self) -> Pixels {
        let width = self.viewport_bounds().size.width;
        if width <= Pixels::ZERO {
            return Pixels::ZERO;
        }
        let pane = if self.split { width / 2. } else { width };
        (self.text_width + self.numbers_width - pane).max(Pixels::ZERO)
    }
}

impl ScrollbarHandle for SharedHorizontal {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.list.0.borrow().base_handle.bounds()
    }

    fn offset(&self) -> Point<Pixels> {
        point(self.offset.get().max(-self.max()), Pixels::ZERO)
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        self.offset.set(offset.x.clamp(-self.max(), Pixels::ZERO));
    }

    fn content_size(&self) -> Size<Pixels> {
        let mut size = self.viewport_bounds().size;
        size.width += self.max();
        size
    }
}

impl Foundation {
    pub(crate) fn diff_action_context(&self, context: &mut ActionContext) {
        let active = self.documents.active();
        context.git_file = active.is_some_and(|doc| {
            !doc.is_diff()
                && doc.key().is_some_and(|key| {
                    self.git
                        .session
                        .as_ref()
                        .is_some_and(|session| key.path().starts_with(session.repo.worktree()))
                })
        });
        context.git_view = active
            .and_then(|doc| doc.diff())
            .is_some_and(|tab| matches!(&tab.content, Some(Ok(_))));
        if active.is_some_and(|doc| doc.is_diff()) {
            context.editor_focused = false;
            context.read_only = true;
        }
        self.local_history_action_context(context);
    }

    pub(crate) fn show_active_diff(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self
            .documents
            .active()
            .filter(|doc| !doc.is_diff())
            .and_then(|doc| doc.key().map(|key| key.path().to_owned()))
        else {
            return;
        };
        self.open_git_diff(path, DiffBase::HeadVsWorktree, cx);
    }

    /// Open a repository path even when it has no document or worktree file.
    pub(crate) fn open_git_diff(
        &mut self,
        path: PathBuf,
        base: DiffBase,
        cx: &mut Context<Self>,
    ) -> Option<DocumentId> {
        let root = self.git.session.as_ref()?.repo.worktree();
        if !matches!(self.git.state.repo, Repo::Ready(_)) {
            return None;
        }
        let path = if path.is_absolute() {
            path
        } else {
            root.join(path)
        };
        let relative = path.strip_prefix(root).ok()?;
        if relative.as_os_str().is_empty()
            || !relative
                .components()
                .all(|part| matches!(part, std::path::Component::Normal(_)))
        {
            return None;
        }
        self.commit_composition();
        self.flush_pending_command(cx);
        self.break_edit_run();
        let id = self.open_diff_tab(path, base, cx);
        self.sync_diff_tab(cx);
        Some(id)
    }

    pub(crate) fn open_revision_pair(
        &mut self,
        pair: RevisionPair,
        cx: &mut Context<Self>,
    ) -> Option<DocumentId> {
        let path = pair.right.1.clone();
        let key = self.diff.revision_key(pair);
        self.open_git_diff(path, DiffBase::Revisions(key), cx)
    }

    pub(crate) fn open_agent_proposal(
        &mut self,
        id: &str,
        row: usize,
        edit_index: usize,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<DocumentId> {
        let chat = self.agent_chat.chat(id)?;
        let model = &chat.conversation.session;
        let item = model.items().get(row.checked_sub(model.dropped())?)?;
        let path = item.edits().nth(edit_index)?.path.clone();
        let rows = Arc::clone(
            chat.conversation
                .previews
                .get(&row)?
                .result(edit_index)?
                .as_ref()
                .ok()?,
        );
        let base = DiffBase::AgentProposal {
            session: chat.parse_owner,
            row,
            edit_index,
        };
        self.commit_composition();
        self.flush_pending_command(cx);
        self.break_edit_run();
        let tab = self.open_diff_tab(path, base, cx);
        self.documents.get_mut(tab)?.diff_mut()?.content = Some(Ok(rows));
        self.diff.tabs.entry(tab).or_default().agent_chat_id = Some(id.to_owned());
        self.focus_editor(window, cx);
        Some(tab)
    }

    fn open_diff_tab(
        &mut self,
        path: PathBuf,
        base: DiffBase,
        cx: &mut Context<Self>,
    ) -> DocumentId {
        let mut tab = DiffTab::new(path.clone(), base);
        if let DiffBase::Revisions(key) = base {
            tab.revision_label = self.diff.revisions.get(key.0).map(|pair| pair.label());
        }
        let id = self.documents.open_view(path, GitView::Diff(tab));
        self.ensure_active_tab_visible();
        cx.notify();
        id
    }

    pub(crate) fn open_perf_diff(
        &mut self,
        path: PathBuf,
        before: Arc<crate::state::git_markers::Base>,
        after: Buffer,
        cx: &mut Context<Self>,
    ) {
        crate::measurement::record(|m| m.git_diff_requested(crate::measurement::now()));
        let id = self.open_diff_tab(path, DiffBase::HeadVsWorktree, cx);
        self.diff.tabs.entry(id).or_default().perf = true;
        let work = cx.background_executor().spawn(async move {
            let rows = DiffRows::build(
                before.head.as_deref().unwrap_or_default(),
                after.to_string().as_bytes(),
            );
            (None, rows)
        });
        self.await_diff(id, None, work, cx);
    }

    fn diff_source(&self, tab: &DiffTab) -> Option<&crate::state::documents::Document> {
        if !tab.base.uses_worktree() {
            return None;
        }
        self.documents
            .tabs
            .iter()
            .find(|doc| doc.matches_file_path(&tab.path) && doc.dirty && doc.buffer.is_some())
    }

    fn diff_request(&self, tab: &DiffTab) -> Request {
        Request {
            epoch: if matches!(tab.base, DiffBase::Revisions(_)) {
                0
            } else {
                self.git.marker_epoch
            },
            source: self.diff_source(tab).map(|doc| (doc.id, doc.version)),
        }
    }

    pub(crate) fn sync_diff_tab(&mut self, cx: &mut Context<Self>) {
        self.sync_local_history(cx);
        self.diff
            .tabs
            .retain(|id, _| self.documents.get(*id).is_some_and(|doc| doc.is_diff()));
        let Some(doc) = self.documents.active() else {
            return;
        };
        if doc.local_history().is_some() {
            self.sync_local_history_tab(cx);
            return;
        }
        let Some(GitView::Diff(tab)) = &doc.view else {
            return;
        };
        let id = doc.id;
        let request = self.diff_request(tab);
        let ui = self.diff.tabs.entry(id).or_default();
        if ui.perf || ui.agent_chat_id.is_some() || ui.request == Some(request) {
            return;
        }
        let path = tab.path.clone();
        let base = tab.base;
        let Some(repo) = self
            .git
            .session
            .as_ref()
            .map(|session| Arc::clone(&session.repo))
            .filter(|_| matches!(self.git.state.repo, Repo::Ready(_)))
        else {
            let doc = self.documents.get_mut(id).unwrap();
            doc.diff_mut().unwrap().content =
                Some(Err("The Git repository is unavailable.".into()));
            return;
        };
        if let DiffBase::Revisions(key) = base {
            self.load_revision_diff(id, key, request, cx);
            return;
        }
        let loaded = self.diff.filters.get(&path).copied().or_else(|| {
            self.documents
                .tabs
                .iter()
                .find(|doc| doc.matches_file_path(&path))
                .and_then(|doc| doc.changes.base.as_ref().map(|base| base.filtered))
        });
        let buffer = request.source.and_then(|(id, _)| {
            self.documents
                .get(id)?
                .buffer
                .as_ref()
                .map(Buffer::snapshot)
        });
        self.diff.tabs.get_mut(&id).unwrap().request = Some(request);
        let work = cx.background_executor().spawn(async move {
            let filtered = match loaded.map_or_else(|| repo.has_content_filter(&path), Ok) {
                Ok(filtered) => filtered,
                Err(error) => return (None, Err(format!("Could not read diff: {error}"))),
            };
            let result = if filtered {
                Err("Changes unavailable for filtered files".into())
            } else {
                read_diff(&repo, &path, base, buffer)
            };
            (Some((path, filtered)), result)
        });
        self.await_diff(id, Some(request), work, cx);
    }

    fn load_revision_diff(
        &mut self,
        id: DocumentId,
        key: RevisionKey,
        request: Request,
        cx: &mut Context<Self>,
    ) {
        let Some(pair) = self.diff.revisions.get(key.0).cloned() else {
            return;
        };
        let Some(session) = &self.git.session else {
            return;
        };
        let repo = Arc::clone(&session.repo);
        let read = self.git_read_cancellable(
            move |repo, cancel| read_revision_diff(repo, &pair, cancel),
            move |this, outcome, cx| {
                if !this
                    .git
                    .session
                    .as_ref()
                    .is_some_and(|session| Arc::ptr_eq(&session.repo, &repo))
                {
                    return;
                }
                let (Some(ui), Some(tab)) = (
                    this.diff.tabs.get_mut(&id),
                    this.documents.get_mut(id).and_then(|doc| doc.diff_mut()),
                ) else {
                    return;
                };
                if tab.base != DiffBase::Revisions(key) {
                    return;
                }
                ui.revision_read = None;
                match outcome {
                    ReadOutcome::Done(result) => tab.content = Some(result),
                    ReadOutcome::Dropped | ReadOutcome::Cancelled => {
                        ui.request = None;
                        this.sync_diff_tab(cx);
                    }
                }
                cx.notify();
            },
            cx,
        );
        if let Some(read) = read {
            let ui = self.diff.tabs.get_mut(&id).unwrap();
            ui.request = Some(request);
            ui.revision_read = Some(read);
        }
    }

    fn await_diff(
        &mut self,
        id: DocumentId,
        request: Option<Request>,
        work: Task<(Option<(PathBuf, bool)>, Result<Arc<DiffRows>, String>)>,
        cx: &mut Context<Self>,
    ) {
        let task = cx.spawn(async move |this, cx| {
            let (filter, result) = work.await;
            let _ = this.update(cx, |this, cx| {
                let Some(ui) = this.diff.tabs.get_mut(&id) else {
                    return;
                };
                ui.task = None;
                let Some(tab) = this.documents.get(id).and_then(|doc| doc.diff()) else {
                    return;
                };
                if request.is_some_and(|request| {
                    this.diff_request(tab) != request
                        || !matches!(this.git.state.repo, Repo::Ready(_))
                }) {
                    this.sync_diff_tab(cx);
                    return;
                }
                if let Some((path, filtered)) = filter {
                    this.diff.filters.insert(path, filtered);
                }
                this.diff.tabs.get_mut(&id).unwrap().change = None;
                this.documents
                    .get_mut(id)
                    .unwrap()
                    .diff_mut()
                    .unwrap()
                    .content = Some(result);
                cx.notify();
            });
        });
        self.diff.tabs.get_mut(&id).unwrap().task = Some(task);
    }

    pub(crate) fn diff_ui(&self, id: DocumentId) -> Option<&TabUi> {
        self.diff.tabs.get(&id)
    }

    pub(crate) fn toggle_diff_layout(&mut self, cx: &mut Context<Self>) {
        let height = self.editor_theme(cx).scales.typography.code_md.line;
        let Some(id) = self.documents.active else {
            return;
        };
        let Some(tab) = self.documents.get_mut(id).and_then(|doc| doc.diff_mut()) else {
            return;
        };
        let other = tab.mode.other();
        if let Some(Ok(data)) = &tab.content
            && let Some(ui) = self.diff.tabs.get_mut(&id)
        {
            let from = data.layout(tab.mode);
            let to = data.layout(other);
            let top = ui.top(height).min(from.rows.len().saturating_sub(1));
            let change = ui.selected_change(from, height);
            ui.reveal(anchor(&from.rows, &to.rows, top));
            ui.change = change;
        }
        tab.mode = other;
        cx.notify();
    }

    pub(crate) fn jump_diff_change(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self
            .documents
            .active()
            .is_some_and(|doc| doc.merge().is_some())
        {
            self.jump_merge_change(forward, cx);
            return;
        }
        let Some(doc) = self.documents.active() else {
            return;
        };
        let Some(tab) = doc.diff() else { return };
        let height = self.editor_theme(cx).scales.typography.code_md.line;
        let (Some(Ok(data)), Some(ui)) = (&tab.content, self.diff.tabs.get_mut(&doc.id)) else {
            return;
        };
        let rows = data.layout(tab.mode);
        let top = ui.top(height);
        let selected = ui.selected_change(rows, height);
        let next = if forward {
            Some(selected.map_or_else(
                || rows.changes.partition_point(|&row| row < top),
                |index| index + 1,
            ))
        } else {
            selected
                .unwrap_or_else(|| rows.changes.partition_point(|&row| row < top))
                .checked_sub(1)
        };
        let Some(next) = next.filter(|&index| index < rows.changes.len()) else {
            return;
        };
        ui.change = Some(next);
        ui.reveal(rows.changes[next]);
        cx.notify();
    }

    pub(crate) fn git_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let doc = self.documents.active()?;
        if doc.local_history().is_some() {
            return self.local_history_view(a, cx);
        }
        let tab = doc.diff()?;
        let ui = self.diff.tabs.get(&doc.id)?;
        if let (
            DiffBase::AgentProposal {
                row, edit_index, ..
            },
            Some(id),
        ) = (tab.base, &ui.agent_chat_id)
        {
            let controls = self.agent_proposal_controls(id, row, edit_index, a, cx);
            return Some(self.diff_pane(
                tab,
                ui,
                &tab.path,
                "Preparing diff…",
                Some(ChangeControl::Header(controls)),
                cx,
            ));
        }
        if matches!(tab.base, DiffBase::Revisions(_)) {
            let path = self
                .git
                .marker_root
                .as_ref()
                .map(|root| self.git_display_path(root, &tab.path))
                .unwrap_or_else(|| tab.path.file_name().map(PathBuf::from).unwrap_or_default());
            return Some(self.diff_pane(tab, ui, &path, "Loading diff…", None, cx));
        }
        let relative = self
            .git
            .session
            .as_ref()
            .and_then(|session| tab.path.strip_prefix(session.repo.worktree()).ok())
            .unwrap_or(&tab.path);
        Some(self.diff_pane(tab, ui, relative, "Loading diff…", None, cx))
    }

    fn diff_pane(
        &self,
        tab: &DiffTab,
        ui: &TabUi,
        relative: &Path,
        placeholder: &str,
        change_control: Option<ChangeControl>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let (header_control, row_control) = match change_control {
            Some(ChangeControl::Header(header)) => (Some(header), None),
            Some(ChangeControl::Rows(rows)) => (None, Some(rows)),
            None => (None, None),
        };
        let a = self.editor_theme(cx);
        let s = &a.scales;
        let c = &a.theme.color;
        let path = relative.to_string_lossy().into_owned();
        let height = s.typography.code_md.line;
        let data = tab.content.as_ref().and_then(|result| result.as_ref().ok());
        let rows = data.map(|data| data.layout(tab.mode));
        let change = rows.and_then(|rows| ui.selected_change(rows, height));
        let count = rows.map_or(0, |rows| rows.changes.len());
        let first = rows.map_or(0, |rows| {
            rows.changes.partition_point(|&row| row < ui.top(height))
        });
        let counter = match change {
            Some(change) => format!("{} of {count}", change + 1),
            None if count == 1 => "1 change".to_owned(),
            None => format!("{count} changes"),
        };
        let header = div()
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
                    .min_w(length(s.space.step_0))
                    .text_ellipsis()
                    .debug_selector({
                        let path = path.clone();
                        move || format!("diff-path:{path}")
                    })
                    .child(path),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(color(c.text_secondary))
                    .child(
                        tab.revision_label.clone().map_or_else(
                            || SharedString::from(tab.base.label()),
                            SharedString::from,
                        ),
                    ),
            )
            .when(data.is_some(), |header| {
                header
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(color(c.text_secondary))
                            .child(counter),
                    )
                    .child(
                        diff_button("diff-previous", "Previous", change.unwrap_or(first) > 0, a)
                            .on_click(
                                cx.listener(|this, _, _, cx| this.jump_diff_change(false, cx)),
                            ),
                    )
                    .child(
                        diff_button(
                            "diff-next",
                            "Next",
                            change.map_or(first, |i| i + 1) < count,
                            a,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.jump_diff_change(true, cx))),
                    )
                    .child(
                        diff_button(
                            "diff-layout",
                            match tab.mode {
                                DiffMode::SideBySide => "Side by Side",
                                DiffMode::Unified => "Unified",
                            },
                            true,
                            a,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_diff_layout(cx))),
                    )
            });
        let body = match &tab.content {
            Some(Ok(data)) if !data.layout(tab.mode).rows.is_empty() => {
                let font =
                    cx.text_system()
                        .resolve_font(&a.font(true, &s.typography.code_md, false));
                let advance = cx
                    .text_system()
                    .ch_advance(font, length(s.typography.code_md.size))
                    .unwrap_or(length(s.typography.code_md.size));
                render_rows(Arc::clone(data), tab.mode, ui, advance, a, row_control)
            }
            other => div()
                .px(length(s.space.step_2))
                .py(length(s.space.step_2))
                .text_color(color(c.text_secondary))
                .child(match other {
                    None => placeholder.to_owned(),
                    Some(Err(error)) => error.clone(),
                    Some(Ok(_)) => "No changes".to_owned(),
                })
                .into_any_element(),
        };
        div()
            .id("git-diff")
            .debug_selector(|| "git-diff".into())
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(header)
            .children(header_control)
            .child(body)
    }
}

fn read_revision_diff(
    repo: &Repository,
    pair: &RevisionPair,
    cancel: &Cancel,
) -> Result<Arc<DiffRows>, String> {
    let read = |(oid, path): &(String, PathBuf)| {
        repo.read_commit_blob_cancellable(oid, path, cancel)
            .map(|blob| blob.unwrap_or_default())
            .map_err(|error| format!("Could not read diff: {error}"))
    };
    let left = pair
        .left
        .as_ref()
        .map(read)
        .transpose()?
        .unwrap_or_default();
    DiffRows::build(&left, &read(&pair.right)?)
}

fn read_diff(
    repo: &Repository,
    path: &Path,
    base: DiffBase,
    buffer: Option<Buffer>,
) -> Result<Arc<DiffRows>, String> {
    let left = if base == DiffBase::WorktreeVsIndex {
        Revision::Index
    } else {
        Revision::Head
    };
    let left = repo
        .read_blob(left, path)
        .map_err(|error| format!("Could not read diff: {error}"))?
        .unwrap_or_default();
    let right = match base {
        DiffBase::IndexVsHead => repo
            .read_blob(Revision::Index, path)
            .map_err(|error| format!("Could not read diff: {error}"))?
            .unwrap_or_default(),
        _ => match buffer {
            Some(buffer) => buffer.serialize().into_bytes(),
            None => read_worktree(repo.worktree(), path)
                .map_err(|error| format!("Could not read diff: {error}"))?,
        },
    };
    DiffRows::build(&left, &right)
}

pub(crate) fn read_worktree(root: &Path, path: &Path) -> io::Result<Vec<u8>> {
    read_worktree_with(root, path, |path| fs::read(path))
}

pub(crate) fn read_worktree_with(
    root: &Path,
    path: &Path,
    read_file: impl FnOnce(&Path) -> io::Result<Vec<u8>>,
) -> io::Result<Vec<u8>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    if metadata.is_file() && path.canonicalize()?.starts_with(root) {
        read_file(path)
    } else if metadata.is_symlink()
        && path.parent().is_some_and(|parent| {
            parent
                .canonicalize()
                .is_ok_and(|parent| parent.starts_with(root))
        })
    {
        fs::read_link(path).map(|target| target.as_os_str().as_encoded_bytes().to_vec())
    } else {
        Err(io::Error::other("This path is not a worktree file."))
    }
}

pub(crate) fn diff_button(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    a: &ThemeAdapter,
) -> Stateful<Div> {
    let s = &a.scales;
    let c = &a.theme.color;
    div()
        .id(id)
        .debug_selector(move || id.into())
        .flex_shrink_0()
        .px(length(s.space.step_2))
        .rounded(length(s.radius.sm))
        .text_color(color(if enabled {
            c.text_primary
        } else {
            c.text_disabled
        }))
        .when(enabled, |el| {
            el.cursor_pointer().hover(|el| el.bg(color(c.fill_hover)))
        })
        .child(label)
}

type RowControl = Box<dyn Fn(usize, &gpui::App) -> Option<AnyElement>>;

enum ChangeControl {
    Header(AnyElement),
    Rows(RowControl),
}

pub(crate) fn render_rows(
    data: Arc<DiffRows>,
    mode: DiffMode,
    ui: &TabUi,
    advance: Pixels,
    a: &ThemeAdapter,
    change_control: Option<RowControl>,
) -> AnyElement {
    let s = &a.scales;
    let c = &a.theme.color;
    let number_width = advance * (data.line_count().to_string().len() + 2) as f32
        + length(2. * s.metric.diff_number_pad_x);
    let style = RowStyle {
        height: length(s.typography.code_md.line),
        number_width,
        advance,
        number_padding: length(s.metric.diff_number_pad_x),
        border: length(s.border.hairline),
        border_color: color(c.border_subtle),
        filler: color(c.diff_filler_background),
        added: color(c.diff_added_background),
        removed: color(c.diff_removed_background),
        number: color(c.editor_line_number),
        number_active: color(c.editor_line_number_active),
    };
    let split = mode == DiffMode::SideBySide;
    let horizontal = SharedHorizontal {
        list: ui.scroll.clone(),
        offset: Rc::clone(&ui.horizontal),
        text_width: style.advance * data.columns as f32,
        numbers_width: number_width * if split { 1. } else { 2. },
        split,
    };
    let scroll = ui.scroll.clone();
    let scroll_horizontal = horizontal.clone();
    let event_horizontal = horizontal.clone();
    let sample_scroll = scroll.clone();
    let row_count = data.layout(mode).rows.len();
    let hunks = data.hunks;
    #[cfg(test)]
    let shaped = Rc::clone(&ui.shaped);
    let list = uniform_list("diff-rows", row_count, move |range, _, cx| {
        #[cfg(test)]
        shaped.borrow_mut().extend(range.clone());
        let x = scroll_horizontal.offset().x;
        range
            .map(|index| {
                let rows = data.layout(mode);
                let row = rows.rows[index];
                let control = change_control.as_ref().and_then(|control| {
                    let change = rows.changes.binary_search(&index).ok()?;
                    control(change, cx)
                });
                style.row(index, row, &data, split, x, control)
            })
            .collect()
    })
    .with_width_from_item(Some(ui.top(s.typography.code_md.line)))
    .size_full()
    .track_scroll(&scroll);

    div()
        .id("diff-viewport")
        .debug_selector(|| "diff-viewport".into())
        .relative()
        .flex_1()
        .min_h(length(s.space.step_0))
        .overflow_hidden()
        .font_family(a.code_family())
        .text_size(length(s.typography.code_md.size))
        .line_height(style.height)
        .child(list)
        .child(diff_scrollbar(
            Scrollbar::vertical(&scroll).mode(ScrollbarMode::Hover),
            a,
        ))
        .child(diff_scrollbar(
            Scrollbar::horizontal(&horizontal).mode(ScrollbarMode::Hover),
            a,
        ))
        .on_scroll(move |event, window, _| {
            let offset = event.delta.pixel_delta(style.height);
            if offset.x != Pixels::ZERO {
                event_horizontal
                    .set_offset(event_horizontal.offset() + point(offset.x, Pixels::ZERO));
                window.refresh();
            }
        })
        .when(ui.perf, |el| {
            el.child(
                canvas(
                    |_, _, _| (),
                    move |_, _, _, _| {
                        let y = f32::from(-sample_scroll.0.borrow().base_handle.offset().y);
                        crate::measurement::record(|m| {
                            m.git_diff_painted(
                                mode,
                                y,
                                row_count,
                                hunks,
                                crate::measurement::now(),
                            );
                        });
                    },
                )
                .absolute()
                .size_full(),
            )
        })
        .into_any_element()
}

pub(crate) fn diff_scrollbar(bar: Scrollbar, a: &ThemeAdapter) -> Scrollbar {
    let s = &a.scales;
    let c = &a.theme.color;
    let track_size = length(s.metric.scrollbar_width);
    let thumb_size = length(s.metric.scrollbar_width - s.metric.scrollbar_inset);
    bar.styles(|styles| {
        styles
            .track(|style| {
                style
                    .bg(no_fill())
                    .border_color(no_fill())
                    .width(track_size)
            })
            .thumb(|style| {
                style
                    .inset(length(s.metric.scrollbar_inset))
                    .radius(length(s.radius.full))
                    .bg(color(c.scrollbar_thumb))
                    .width(thumb_size)
            })
    })
}

#[derive(Clone, Copy)]
pub(crate) struct RowStyle {
    height: Pixels,
    number_width: Pixels,
    advance: Pixels,
    number_padding: Pixels,
    border: Pixels,
    border_color: gpui::Hsla,
    filler: gpui::Hsla,
    added: gpui::Hsla,
    removed: gpui::Hsla,
    number: gpui::Hsla,
    number_active: gpui::Hsla,
}

pub(crate) enum Staging {
    Hunk(AnyElement),
    Line(AnyElement),
}

impl RowStyle {
    pub(crate) fn new(lines: usize, a: &ThemeAdapter, cx: &gpui::App) -> Self {
        let s = &a.scales;
        let c = &a.theme.color;
        let font = cx
            .text_system()
            .resolve_font(&a.font(true, &s.typography.code_md, false));
        let advance = cx
            .text_system()
            .ch_advance(font, length(s.typography.code_md.size))
            .unwrap_or(length(s.typography.code_md.size));
        let number_width = advance * (lines.to_string().len() + 2) as f32
            + length(2. * s.metric.diff_number_pad_x);
        Self {
            height: length(s.typography.code_md.line),
            number_width,
            advance,
            number_padding: length(s.metric.diff_number_pad_x),
            border: length(s.border.hairline),
            border_color: color(c.border_subtle),
            filler: color(c.diff_filler_background),
            added: color(c.diff_added_background),
            removed: color(c.diff_removed_background),
            number: color(c.editor_line_number),
            number_active: color(c.editor_line_number_active),
        }
    }

    pub(crate) fn merge_row(
        self,
        pane: &'static str,
        row: usize,
        text: &str,
        x: Pixels,
        fill: Option<gpui::Hsla>,
    ) -> Stateful<Div> {
        div()
            .id((pane, row))
            .debug_selector(move || format!("{pane}-row-{row}"))
            .h(self.height)
            .w_full()
            .flex()
            .overflow_hidden()
            .when_some(fill, |el, fill| el.bg(fill))
            .child(self.number(Some(row as u32), fill.is_some(), ""))
            .child(self.text(text, x, "merge-side-text"))
    }

    fn number(self, line: Option<u32>, changed: bool, sign: &str) -> Div {
        div()
            .w(self.number_width)
            .h_full()
            .flex_shrink_0()
            .pr(self.number_padding)
            .text_color(if changed {
                self.number_active
            } else {
                self.number
            })
            .text_align(gpui::TextAlign::Right)
            .child(line.map_or_else(String::new, |line| format!("{}{sign}", line + 1)))
    }

    fn text(self, content: &str, x: Pixels, id: &'static str) -> Stateful<Div> {
        div()
            .id(id)
            .debug_selector(move || id.into())
            .relative()
            .flex_1()
            .h_full()
            .overflow_hidden()
            .child(
                div()
                    .id("diff-text-offset")
                    .debug_selector(move || format!("{id}-offset"))
                    .absolute()
                    .left(x)
                    .top(Pixels::ZERO)
                    .whitespace_nowrap()
                    .child(content.replace('\t', "    ")),
            )
    }

    fn row(
        self,
        index: usize,
        row: Row,
        data: &DiffRows,
        split: bool,
        x: Pixels,
        control: Option<AnyElement>,
    ) -> AnyElement {
        let changed = row.kind != RowKind::Context;
        let fill = |line: Option<u32>, ink| {
            if line.is_none() {
                Some(self.filler)
            } else if changed {
                Some(ink)
            } else {
                None
            }
        };

        let grid = div()
            .id(("diff-row", index))
            .debug_selector(move || format!("diff-row-{index}"))
            .h(self.height)
            .w_full()
            .flex();
        let grid = grid.when(control.is_some(), |grid| grid.relative());
        let row = if split {
            grid.child(
                div()
                    .w(gpui::relative(0.5))
                    .flex()
                    .overflow_hidden()
                    .border_r(self.border)
                    .border_color(self.border_color)
                    .when_some(fill(row.left, self.removed), |el, fill| el.bg(fill))
                    .child(self.number(row.left, changed, if changed { " −" } else { "" }))
                    .child(self.text(line_text(&data.left, row.left), x, "diff-left-text")),
            )
            .child(
                div()
                    .w(gpui::relative(0.5))
                    .flex()
                    .overflow_hidden()
                    .when_some(fill(row.right, self.added), |el, fill| el.bg(fill))
                    .child(self.number(row.right, changed, if changed { " +" } else { "" }))
                    .child(self.text(line_text(&data.right, row.right), x, "diff-right-text")),
            )
        } else {
            let text = row
                .right
                .map(|line| data.right.line(line))
                .unwrap_or_else(|| line_text(&data.left, row.left));
            self.unified_row(grid, row, text, x, None, None)
        };
        row.children(control).into_any_element()
    }

    pub(crate) fn preview_width(self, columns: usize) -> Pixels {
        self.number_width * 2. + self.advance * columns as f32
    }

    pub(crate) fn preview_row(
        self,
        index: usize,
        row: Row,
        text: &str,
        staging: Option<Staging>,
    ) -> AnyElement {
        self.unified_row(
            div()
                .id(("commit-preview-line", index))
                .debug_selector(move || format!("commit-preview-line-{index}"))
                .h(self.height)
                .w_full()
                .flex(),
            row,
            text,
            Pixels::ZERO,
            staging,
            Some(index),
        )
        .into_any_element()
    }

    pub(crate) fn hunk_header(
        self,
        index: usize,
        label: String,
        staging: Option<Staging>,
    ) -> AnyElement {
        div()
            .id(("commit-hunk", index))
            .debug_selector(move || format!("commit-hunk-{index}"))
            .h(self.height)
            .w_full()
            .flex()
            .items_center()
            .bg(self.filler)
            .text_color(self.number_active)
            .child(
                div()
                    .min_w(Pixels::ZERO)
                    .flex_1()
                    .px(self.number_padding)
                    .truncate()
                    .child(label),
            )
            .when_some(staging, |el, staging| match staging {
                Staging::Hunk(control) => el.child(control),
                Staging::Line(_) => el,
            })
            .into_any_element()
    }

    fn unified_row(
        self,
        grid: Stateful<Div>,
        row: Row,
        text: &str,
        x: Pixels,
        staging: Option<Staging>,
        preview_index: Option<usize>,
    ) -> Stateful<Div> {
        let changed = row.kind != RowKind::Context;
        grid.when(changed, |el| {
            el.bg(if row.kind == RowKind::Removed {
                self.removed
            } else {
                self.added
            })
        })
        .when_some(staging, |el, staging| match staging {
            Staging::Line(control) => el.child(
                div()
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .px(self.number_padding)
                    .child(control),
            ),
            Staging::Hunk(_) => el,
        })
        .child(self.number(
            row.left,
            changed,
            if row.kind == RowKind::Removed {
                " −"
            } else {
                ""
            },
        ))
        .child(self.number(
            row.right,
            changed,
            if row.kind == RowKind::Added { " +" } else { "" },
        ))
        .child(
            self.text(text, x, "diff-unified-text")
                .when_some(preview_index, |el, index| {
                    el.debug_selector(move || format!("commit-preview-text-{index}"))
                }),
        )
    }
}

fn line_text(text: &DiffText, line: Option<u32>) -> &str {
    line.map_or("", |line| text.line(line))
}

pub(crate) fn register(
    el: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    el.when(ActionId::ShowDiff.spec().enabled(context, true), |el| {
        el.on_action(cx.listener(|this, _: &actions::ShowDiff, window, cx| {
            this.show_active_diff(cx);
            this.focus_editor(window, cx);
        }))
    })
    .when(
        ActionId::ToggleDiffLayout.spec().enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::ToggleDiffLayout, _, cx| {
                    this.toggle_diff_layout(cx)
                }),
            )
        },
    )
    .when(ActionId::NextChange.spec().enabled(context, true), |el| {
        el.on_action(
            cx.listener(|this, _: &actions::NextChange, _, cx| this.jump_diff_change(true, cx)),
        )
        .on_action(
            cx.listener(|this, _: &actions::PreviousChange, _, cx| {
                this.jump_diff_change(false, cx)
            }),
        )
    })
    .map(|el| crate::local_history_view::register(el, context, cx))
}

#[path = "local_history_view.rs"]
pub(crate) mod local_history_view;
