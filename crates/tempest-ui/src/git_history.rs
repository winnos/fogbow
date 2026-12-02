//! The virtualized History tab and its cancellable reads.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{prelude::*, *};
use tempest_git::{Cancel, GitError, PathChange, RangeHistoryStart, Repository};

use crate::{
    foundation::Foundation,
    git::ReadOutcome,
    git_log::{git_commit_cells, git_commit_row},
    state::{
        actions::ActionContext,
        dock::ToolWindowId,
        focus::FocusRegion,
        git::Repo,
        git_history::{
            Entry, HistoryModel, PATH_PAGE, RANGE_PAGE, Row, Scope, commits_in_page, title,
        },
        git_view::{DiffBase, RevisionPair},
        git_window::Tab,
        label::single_line,
        menu::relative_path,
    },
    theme_adapter::{ThemeAdapter, color, length},
    tree::ContextMenuRequest,
};

#[derive(Default)]
pub(crate) struct Host {
    pub(crate) tab: Option<HistoryTab>,
    generation: u64,
}

pub(crate) struct HistoryTab {
    pub(crate) model: HistoryModel,
    pub(crate) read: Option<Cancel>,
    contents: Option<Arc<[u8]>>,
    start: Option<Arc<Start>>,
    scroll: UniformListScrollHandle,
}

impl Drop for HistoryTab {
    fn drop(&mut self) {
        if let Some(read) = &self.read {
            read.cancel();
        }
    }
}

enum Start {
    Path(Option<String>),
    Lines(RangeHistoryStart),
}

struct Page {
    rows: Vec<Row>,
    uncommitted: bool,
    start: Arc<Start>,
}

fn read_page(
    repo: &Repository,
    scope: Scope,
    contents: Option<&[u8]>,
    start: Option<Arc<Start>>,
    skip: usize,
    limit: usize,
    cancel: &Cancel,
) -> Result<Option<Page>, GitError> {
    let path = scope.path();
    let path = path
        .strip_prefix(repo.worktree())
        .map_err(|_| GitError::OutsideProject)?;
    let start = match (start, &scope) {
        (Some(start), _) => start,
        (None, Scope::Lines { start, end, .. }) => {
            if repo.has_content_filter_cancellable(path, cancel)? {
                return Ok(None);
            }
            let contents =
                contents.ok_or_else(|| GitError::Parse("missing buffer snapshot".into()))?;
            Arc::new(Start::Lines(
                repo.range_history_start(path, contents, *start, *end, cancel)?,
            ))
        }
        (None, _) => Arc::new(Start::Path(
            repo.resolve_commit_cancellable("HEAD", cancel)?,
        )),
    };
    let (rows, uncommitted) = match start.as_ref() {
        Start::Lines(range) => {
            let history = repo.range_history_page(range, skip, limit, cancel)?;
            (
                history.entries.into_iter().map(Row::from).collect(),
                history.uncommitted,
            )
        }
        Start::Path(Some(oid)) => (
            repo.path_history_at(
                path,
                oid,
                matches!(scope, Scope::File(_)),
                skip,
                limit,
                cancel,
            )?
            .into_iter()
            .map(Row::from)
            .collect(),
            false,
        ),
        Start::Path(None) => (Vec::new(), false),
    };
    Ok(Some(Page {
        rows,
        uncommitted,
        start,
    }))
}

impl Foundation {
    fn git_history_path(&self, path: &Path) -> Option<PathBuf> {
        let Repo::Ready(ready) = &self.git.state.repo else {
            return None;
        };
        // Tree entries can still use the spelling that opened the project.
        let path = self
            .project_root
            .as_deref()
            .zip(self.canonical_file_operation_root.as_deref())
            .and_then(|(root, canonical)| {
                relative_path(root, path).map(|path| canonical.join(path))
            })
            .unwrap_or_else(|| path.to_owned());
        let relative = path.strip_prefix(&ready.worktree).ok()?;
        relative
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
            .then_some(path)
    }

    pub(crate) fn git_history_tree_target(&self, target: &ContextMenuRequest) -> Option<Scope> {
        let path = self.git_history_path(&target.path)?;
        Some(if target.folder {
            Scope::Folder(path)
        } else {
            Scope::File(path)
        })
    }

    fn git_history_target(&self) -> Option<Scope> {
        if let Some(target) = &self.menu_target {
            return self.git_history_tree_target(target);
        }
        let path = self.documents.active()?.key()?.path();
        self.git_history_path(path).map(Scope::File)
    }

    fn focused_git_history_target(&self, cx: &App) -> Option<Scope> {
        if self.menu_target.is_some() || !self.focus.owns(FocusRegion::Tree) {
            return self.git_history_target();
        }
        if !self.dock.showing(ToolWindowId::Project) {
            return None;
        }
        let tree = self.project.as_ref()?.read(cx);
        let row = tree.state.row_for_key(tree.state.selected()?)?;
        if tree.is_ignored(&row.path, row.is_dir) {
            return None;
        }
        let path = self.git_history_path(&row.path)?;
        Some(if row.is_dir {
            Scope::Folder(path)
        } else {
            Scope::File(path)
        })
    }

    pub(crate) fn focused_git_history_action_context(&self, context: &mut ActionContext, cx: &App) {
        context.git_history_target = self.focused_git_history_target(cx).is_some();
    }

    fn git_history_selection(&self) -> Option<Scope> {
        if self.menu_target.is_some() {
            return None;
        }
        let doc = self.documents.active()?;
        let [selection] = doc.selections.selections.as_slice() else {
            return None;
        };
        let range = selection.range();
        if range.is_empty() {
            return None;
        }
        let buffer = doc.buffer.as_ref()?;
        Some(Scope::Lines {
            path: self.git_history_path(doc.key()?.path())?,
            start: u32::try_from(buffer.byte_to_line(range.start) + 1).ok()?,
            end: u32::try_from(buffer.byte_to_line(range.end - 1) + 1).ok()?,
        })
    }

    pub(crate) fn git_history_action_context(&self, context: &mut ActionContext) {
        context.git_history_target = self.git_history_target().is_some();
        context.git_history_selection = self.git_history_selection().is_some();
    }

    pub(crate) fn run_git_history_action(
        &mut self,
        selection: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_composition();
        let scope = if selection {
            self.git_history_selection()
        } else {
            self.focused_git_history_target(cx)
        };
        self.clear_menu(cx);
        if let Some(scope) = scope {
            let contents = if selection {
                self.documents
                    .active()
                    .and_then(|doc| doc.buffer.as_ref())
                    .map(|buffer| buffer.to_string().into_bytes())
            } else {
                None
            };
            self.show_git_history(scope, contents, window, cx);
        }
    }

    pub(crate) fn show_git_history(
        &mut self,
        scope: Scope,
        contents: Option<Vec<u8>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Repo::Ready(ready) = &self.git.state.repo else {
            return;
        };
        let title = title(
            &scope,
            self.canonical_file_operation_root
                .as_deref()
                .unwrap_or(&ready.worktree),
            &ready.worktree,
        );
        let history = &mut self.git.history;
        history.generation += 1;
        history.tab = Some(HistoryTab {
            model: HistoryModel::new(scope, title, history.generation),
            read: None,
            contents: contents.map(Arc::from),
            start: None,
            scroll: UniformListScrollHandle::new(),
        });
        self.show_git_tab(Tab::History, window, cx);
        self.load_git_history(cx);
    }

    pub(crate) fn close_git_history(&mut self, cx: &mut Context<Self>) {
        self.git.history.tab = None;
        self.git.window.close_history();
        self.load_git_log(cx);
        cx.notify();
    }

    pub(crate) fn sync_git_history_visibility(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = &self.git.history.tab else {
            return;
        };
        if !self.git_tab_showing(Tab::History) {
            if let Some(read) = &tab.read {
                read.cancel();
            }
        } else if tab.model.fetched == 0 {
            self.load_git_history(cx);
        }
    }

    pub(crate) fn load_git_history(&mut self, cx: &mut Context<Self>) {
        if !self.git_tab_showing(Tab::History) {
            return;
        }
        let (Repo::Ready(_), Some(session), Some(tab)) = (
            &self.git.state.repo,
            &self.git.session,
            &mut self.git.history.tab,
        ) else {
            return;
        };
        if tab.model.loading || tab.model.exhausted {
            return;
        }
        let repo = Arc::clone(&session.repo);
        let scope = tab.model.scope.clone();
        let contents = tab.contents.clone();
        let start = tab.start.clone();
        let generation = tab.model.generation;
        let skip = tab.model.fetched;
        let limit = if matches!(scope, Scope::Lines { .. }) {
            RANGE_PAGE
        } else {
            PATH_PAGE
        };
        tab.model.loading = true;
        let read = self.git_read_cancellable(
            move |repo, cancel| {
                read_page(repo, scope, contents.as_deref(), start, skip, limit, cancel)
            },
            move |this, outcome, cx| {
                if !this
                    .git
                    .session
                    .as_ref()
                    .is_some_and(|session| Arc::ptr_eq(&session.repo, &repo))
                {
                    return;
                }
                let Some(tab) = this
                    .git
                    .history
                    .tab
                    .as_mut()
                    .filter(|tab| tab.model.generation == generation)
                else {
                    return;
                };
                tab.read = None;
                tab.model.loading = false;
                match outcome {
                    ReadOutcome::Done(Ok(Some(page))) => {
                        let fetched = commits_in_page(&page.rows);
                        if skip == 0 {
                            tab.model.uncommitted = page.uncommitted;
                            tab.start = Some(page.start);
                            tab.contents = None;
                        }
                        tab.model.adopt(generation, page.rows, fetched, limit);
                    }
                    ReadOutcome::Done(Ok(None)) => {
                        tab.model.exhausted = true;
                        tab.model.message = Some("Changes unavailable for filtered files");
                    }
                    ReadOutcome::Done(Err(error)) => {
                        log::warn!("Could not read Git history: {error}");
                        tab.model.exhausted = true;
                        tab.model.message = Some("Could not read Git history");
                    }
                    ReadOutcome::Dropped => this.load_git_history(cx),
                    ReadOutcome::Cancelled => {}
                }
                cx.notify();
            },
            cx,
        );
        if let Some(tab) = &mut self.git.history.tab {
            tab.model.loading = read.is_some();
            tab.read = read;
        }
        cx.notify();
    }

    pub(crate) fn git_history_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let Some(tab) = &self.git.history.tab else {
            return div().into_any_element();
        };
        let c = &a.theme.color;
        let s = &a.scales;
        let model = &tab.model;
        let status = model.message.or_else(|| {
            model.is_empty().then_some(if model.loading {
                "Loading history…"
            } else {
                "No commits for this path"
            })
        });
        let list = uniform_list(
            "git-history-list",
            model.len(),
            cx.processor(|this, range: std::ops::Range<usize>, window, cx| {
                if let Some(tab) = &this.git.history.tab
                    && tab.model.needs_more(range.end)
                {
                    let generation = tab.model.generation;
                    let owner = cx.entity().downgrade();
                    window.defer(cx, move |_, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            if this
                                .git
                                .history
                                .tab
                                .as_ref()
                                .is_some_and(|tab| tab.model.generation == generation)
                            {
                                this.load_git_history(cx);
                            }
                        });
                    });
                }
                let a = cx.global::<ThemeAdapter>();
                range
                    .filter_map(|index| this.git_history_row(index, a, cx))
                    .collect()
            }),
        )
        .size_full()
        .track_scroll(&tab.scroll);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(length(s.space.step_0))
            .overflow_hidden()
            .child(
                div()
                    .debug_selector(|| "git-history-title".into())
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .h(length(s.metric.diff_header_height))
                    .px(length(s.space.step_2))
                    .border_b(length(s.border.hairline))
                    .border_color(color(c.border_subtle))
                    .child(div().text_ellipsis().child(model.title.clone())),
            )
            .children(status.map(|message| {
                div()
                    .debug_selector(move || format!("git-history-message:{message}"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(model.is_empty(), |el| el.flex_1())
                    .when(!model.is_empty(), |el| {
                        el.h(length(s.metric.tree_row_height))
                    })
                    .text_color(color(c.text_muted))
                    .child(message)
            }))
            .when(!model.is_empty(), |el| {
                el.child(div().flex_1().min_h(length(s.space.step_0)).child(list))
            })
            .into_any_element()
    }

    fn git_history_row(
        &self,
        index: usize,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let Repo::Ready(ready) = &self.git.state.repo else {
            return None;
        };
        let model = &self.git.history.tab.as_ref()?.model;
        let c = &a.theme.color;
        let s = &a.scales;
        let selected = model.selected == Some(index);
        let row = git_commit_row(a)
            .id(("git-history-row", index))
            .debug_selector(move || format!("git-history-row-{index}"))
            .cursor_pointer()
            .when(selected, |row| row.bg(color(c.fill_selected)))
            .when(!selected, |row| {
                row.hover(|style| style.bg(color(c.fill_hover)))
            });
        let row = match model.entry(index)? {
            Entry::Uncommitted => row.child("Uncommitted changes in the selection"),
            Entry::Commit(entry) => {
                let path_cell = |column, path: &Path| {
                    let path = self.git_display_path(&ready.worktree, path);
                    let label = single_line(&path.to_string_lossy());
                    let selector = format!("git-history-{column}-{index}:{label}");
                    div()
                        .debug_selector(move || selector.clone())
                        .text_ellipsis()
                        .max_w(length(s.metric.commit_list_width))
                        .text_color(color(c.text_secondary))
                        .child(label)
                };
                git_commit_cells(row, &entry.commit, div(), a)
                    .child(path_cell("path", &entry.path))
                    .children(
                        entry
                            .previous_path
                            .as_ref()
                            .map(|path| path_cell("previous-path", path)),
                    )
            }
        };
        Some(
            row.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if let Some(tab) = &mut this.git.history.tab {
                    tab.model.selected = Some(index);
                }
                if event.click_count() == 2 {
                    this.open_git_history_diff(index, window, cx);
                } else {
                    this.focus_tool_window(ToolWindowId::Git, window, cx);
                }
                cx.notify();
            }))
            .into_any_element(),
        )
    }

    fn open_git_history_diff(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(model) = self.git.history.tab.as_ref().map(|tab| &tab.model) else {
            return;
        };
        let id = match model.entry(index) {
            Some(Entry::Uncommitted) => {
                self.open_git_diff(model.scope.path().to_owned(), DiffBase::HeadVsWorktree, cx)
            }
            Some(Entry::Commit(row)) => self.open_revision_pair(
                RevisionPair {
                    left: row
                        .commit
                        .parents
                        .first()
                        .filter(|_| row.change != Some(PathChange::Added))
                        .map(|oid| {
                            (
                                oid.clone(),
                                row.previous_path.as_ref().unwrap_or(&row.path).clone(),
                            )
                        }),
                    right: (row.commit.oid.clone(), row.path.clone()),
                },
                cx,
            ),
            None => None,
        };
        if id.is_some() {
            self.focus_editor(window, cx);
        }
    }
}
