use std::{
    cell::Cell,
    collections::HashSet,
    io,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use gpui::{prelude::*, *};
use tempest_project::{IgnoreMatcher, ProjectChange, ProjectEvent};
use tempest_scopes::{BuiltIn, Membership, ScopeRef};
use tempest_text::Buffer;
use tempest_todo::{TodoIndex, TodoItem};

use crate::{
    foundation::Foundation,
    scope_picker::Site,
    state::{
        analysis::Passive,
        dialog::Dialog,
        dock::ToolWindowId,
        git::Repo,
        settings::{TodoPattern, compile_todo_patterns},
        todo::{Model, Pending, Row, Snapshot, Update, snapshot},
        virtual_tree::Key,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

pub(crate) struct Panel {
    pub(crate) scope: ScopeRef,
    pub(crate) model: Model,
    pub(crate) snapshot: Arc<Snapshot>,
    pub(crate) started: bool,
    pub(crate) error: Option<String>,
    pub(crate) pending: Pending,
    pub(crate) task: Option<Task<()>>,
    worker: Option<Worker>,
    debounce: Option<Task<()>>,
    pub(crate) scroll: UniformListScrollHandle,
    model_document_paths: Option<Arc<HashSet<PathBuf>>>,
    model_git_generation: u64,
    model_dirty: bool,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            scope: ScopeRef::BuiltIn(BuiltIn::ProjectFiles),
            model: Model::default(),
            snapshot: Arc::default(),
            started: false,
            error: None,
            pending: Pending::default(),
            task: None,
            worker: None,
            debounce: None,
            scroll: UniformListScrollHandle::new(),
            model_document_paths: None,
            model_git_generation: 0,
            model_dirty: false,
        }
    }
}

impl Panel {
    pub(crate) fn settled(&self) -> bool {
        self.started && self.task.is_none() && self.pending.is_empty() && self.error.is_none()
    }
}

struct Worker {
    index: TodoIndex,
    patterns: Vec<TodoPattern>,
    fallback_matcher: Option<IgnoreMatcher>,
}

impl Worker {
    fn update(
        root: &Path,
        worker: Option<Self>,
        pending: Pending,
        matcher: Option<Arc<IgnoreMatcher>>,
        patterns: &[TodoPattern],
    ) -> io::Result<(Self, Arc<Snapshot>)> {
        let worker = if let Some(mut worker) = worker.filter(|worker| worker.patterns == patterns) {
            if pending.rescan {
                // The scan sees disk after every event already in this batch.
                worker.index.apply(&ProjectEvent::Rescan)?;
                worker.fallback_matcher = None;
            } else {
                worker.apply(root, pending, matcher.as_deref())?;
            }
            worker
        } else {
            let compiled = compile_todo_patterns(patterns).map_err(io::Error::other)?;
            Self {
                index: TodoIndex::scan(&root.canonicalize()?, compiled)?,
                patterns: patterns.to_vec(),
                fallback_matcher: None,
            }
        };
        let snapshot = Arc::new(snapshot(&worker.index));
        Ok((worker, snapshot))
    }

    fn apply(
        &mut self,
        root: &Path,
        pending: Pending,
        matcher: Option<&IgnoreMatcher>,
    ) -> io::Result<()> {
        let mut changes = Vec::new();
        for (path, update) in pending.files {
            match update {
                Update::Watch(kind) => changes.push(ProjectChange { path, kind }),
                Update::Save(buffer) => {
                    let matcher = match matcher {
                        Some(matcher) => matcher,
                        None => {
                            if self.fallback_matcher.is_none() {
                                self.fallback_matcher = Some(IgnoreMatcher::new(root, false)?);
                            }
                            self.fallback_matcher.as_ref().unwrap()
                        }
                    };
                    if !matcher.is_ignored(&path, false) {
                        self.index.apply_saved(&path, &buffer.serialize());
                    }
                }
            }
        }
        if !changes.is_empty() {
            self.index.apply(&ProjectEvent::Changes(changes))?;
        }
        Ok(())
    }
}

impl Foundation {
    pub(crate) fn todo_files_changed(&mut self, changes: &[ProjectChange], cx: &mut Context<Self>) {
        if self.todo_window.started {
            self.todo_window.pending.watch(changes);
            self.debounce_todo(cx);
        }
    }

    pub(crate) fn todo_project_rescan(&mut self, cx: &mut Context<Self>) {
        if self.todo_window.started {
            self.todo_window.pending.rescan();
            self.debounce_todo(cx);
        }
    }

    fn debounce_todo(&mut self, cx: &mut Context<Self>) {
        let delay = cx.global::<ThemeAdapter>().scales.motion.todo_debounce_ms;
        self.todo_window.debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(delay as u64))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.todo_window.debounce = None;
                this.sync_todo_index(cx);
            });
        }));
    }

    pub(crate) fn todo_document_saved(
        &mut self,
        path: &Path,
        buffer: &Buffer,
        cx: &mut Context<Self>,
    ) {
        if !self.todo_window.started {
            return;
        }
        let Some(relative) = self.todo_relative_path(path) else {
            return;
        };
        if self
            .todo_ignore_matcher()
            .is_some_and(|matcher| matcher.is_ignored(relative, false))
        {
            return;
        }
        self.todo_window
            .pending
            .files
            .insert(relative.to_owned(), Update::Save(buffer.snapshot()));
        self.todo_window.debounce = None;
        self.sync_todo_index(cx);
    }

    fn todo_relative_path<'a>(&self, path: &'a Path) -> Option<&'a Path> {
        path.strip_prefix(self.canonical_file_operation_root.as_deref()?)
            .ok()
            .filter(|path| !path.as_os_str().is_empty())
    }

    fn sync_todo_index(&mut self, cx: &mut Context<Self>) {
        let showing = self.dock.showing(ToolWindowId::Todo);
        let allowed = self.analysis_allows_project(Passive::TodoIndex);
        let Some(root) = self
            .canonical_file_operation_root
            .as_ref()
            .or(self.project_root.as_ref())
        else {
            return;
        };
        let panel = &mut self.todo_window;
        if panel.task.is_some() || panel.debounce.is_some() {
            return;
        }
        let first_scan = !panel.started && showing && allowed;
        let pending = if first_scan {
            let at = crate::measurement::now();
            crate::measurement::record(|m| {
                if let Some(run) = &mut m.todo_tree {
                    run.scan_started(at);
                }
            });
            Pending::default()
        } else if let Some(pending) = panel.pending.take(allowed) {
            pending
        } else {
            return;
        };
        panel.started = true;
        let root = root.clone();
        let worker = panel.worker.take();
        let matcher = self.todo_ignore_matcher();
        let patterns = self.settings.todo_patterns.clone();
        let scan_patterns = patterns.clone();
        let work = cx
            .background_executor()
            .spawn(async move { Worker::update(&root, worker, pending, matcher, &scan_patterns) });
        self.todo_window.task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                let allowed = this.analysis_allows_project(Passive::TodoIndex);
                let panel = &mut this.todo_window;
                panel.task = None;
                if !allowed {
                    // The discarded result owned the index. Rebuild it on resume.
                    panel.pending.rescan = true;
                    cx.notify();
                    return;
                }
                if this.settings.todo_patterns != patterns {
                    this.sync_todo_index(cx);
                    cx.notify();
                    return;
                }
                match result {
                    Ok((worker, snapshot)) => {
                        panel.worker = Some(worker);
                        panel.snapshot = snapshot;
                        panel.error = None;
                        if first_scan {
                            let at = crate::measurement::now();
                            crate::measurement::record(|m| {
                                if let Some(run) = &mut m.todo_tree {
                                    run.scan_finished(at);
                                }
                            });
                        }
                    }
                    Err(error) => {
                        panel.error = Some(error.to_string());
                        panel.snapshot = Arc::default();
                    }
                }
                panel.model_dirty = true;
                this.sync_todo_index(cx);
                cx.notify();
            });
        }));
    }

    pub(crate) fn sync_todo_window(&mut self, cx: &mut Context<Self>) {
        self.sync_todo_index(cx);
        if !self.dock.showing(ToolWindowId::Todo) {
            return;
        }
        let panel = &self.todo_window;
        let document_paths = match panel.scope {
            ScopeRef::BuiltIn(BuiltIn::OpenFiles | BuiltIn::CurrentFile) => {
                match self.scope_membership(&panel.scope) {
                    Ok(Membership::Paths(paths)) => Some(paths),
                    _ => None,
                }
            }
            _ => None,
        };
        let changed_files = panel.scope == ScopeRef::BuiltIn(BuiltIn::ChangedFiles);
        let git_generation = self.git.status_generation;
        if !panel.model_dirty
            && panel.model_document_paths == document_paths
            && (!changed_files || panel.model_git_generation == git_generation)
        {
            return;
        }
        let membership = if let Some(paths) = &document_paths {
            Membership::Paths(paths.clone())
        } else {
            match self.scope_membership(&panel.scope) {
                Ok(membership) => membership,
                Err(_) => {
                    self.set_todo_scope(ScopeRef::BuiltIn(BuiltIn::ProjectFiles), cx);
                    Membership::All
                }
            }
        };
        let panel = &mut self.todo_window;
        panel.model.rebuild(&panel.snapshot, &membership);
        panel.model_document_paths = document_paths;
        panel.model_git_generation = git_generation;
        panel.model_dirty = false;
    }

    pub(crate) fn todo_scopes_changed(
        &mut self,
        renames: &[(String, String)],
        cx: &mut Context<Self>,
    ) {
        crate::state::scopes::rename(&mut self.todo_window.scope, renames);
        if matches!(self.todo_window.scope, ScopeRef::User(_))
            && self.scope_membership(&self.todo_window.scope).is_err()
        {
            self.set_todo_scope(ScopeRef::BuiltIn(BuiltIn::ProjectFiles), cx);
        }
        self.todo_window.model_dirty = true;
    }

    pub(crate) fn set_todo_scope(&mut self, scope: ScopeRef, cx: &mut Context<Self>) {
        if self.todo_window.scope != scope {
            self.todo_window.scope = scope;
            self.todo_window.model_dirty = true;
            self.todo_window
                .scroll
                .scroll_to_item(0, ScrollStrategy::Top);
            if self.todo_window.scope == ScopeRef::BuiltIn(BuiltIn::ChangedFiles) {
                self.request_git_status();
            }
            cx.notify();
        }
    }

    pub(crate) fn todo_window_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.tool_window_focused(ToolWindowId::Todo)
            || event.keystroke.modifiers != Modifiers::default()
        {
            return false;
        }
        let tree = &mut self.todo_window.model.tree;
        let key = event.keystroke.key.as_str();
        match key {
            "up" => tree.move_selection(-1),
            "down" => tree.move_selection(1),
            "left" | "right" => {
                if let Some(selected) = tree.selected().cloned()
                    && tree.expanded().contains(&selected) == (key == "left")
                {
                    tree.toggle(&selected);
                }
            }
            "enter" => {
                if let Some(selected) = tree.selected().cloned() {
                    self.activate_todo_row(&selected, window, cx);
                }
                return true;
            }
            _ => return false,
        }
        if let Some(index) = tree
            .rows()
            .iter()
            .position(|row| Some(&row.key) == tree.selected())
        {
            self.todo_window
                .scroll
                .scroll_to_item(index, ScrollStrategy::Nearest);
        }
        cx.notify();
        true
    }

    fn activate_todo_row(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        match self.todo_window.model.tree.get(key) {
            Some(Row::File { .. }) => {
                self.todo_window.model.tree.toggle(key);
                cx.notify();
            }
            Some(Row::Hit(item)) => self.open_todo_item(item.clone(), window, cx),
            None => {}
        }
    }

    fn open_todo_item(&mut self, item: Arc<TodoItem>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.canonical_file_operation_root.clone() else {
            return;
        };
        let path = root.join(&item.path);
        self.flush_pending_command(cx);
        self.sync_navigation_history();
        self.focus_editor(window, cx);
        window.notify_text_input_changed(&self.focus_handle);
        if let Some(key) = self
            .documents
            .tabs
            .iter()
            .find(|doc| doc.view.is_none() && doc.matches_file_path(&path))
            .and_then(|doc| doc.key())
            .cloned()
            && let Some(id) = self.activate_configured_navigation(&key, None)
        {
            self.place_todo_item(id, &item, cx);
            return;
        }
        let request = self.navigation.checkpoint(&self.documents, 0);
        let project = self.project.clone();
        let task = cx
            .background_executor()
            .spawn(async move { crate::document_view::read_document(path, Some(root)) });
        cx.spawn(async move |this, cx| {
            let opened = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.project != project
                    || !this.navigation.origin_current(&request, &this.documents)
                    || !this.editor_focused()
                {
                    return;
                }
                match opened {
                    Ok(opened) => {
                        let key = opened.0.disk.key().clone();
                        if let Some(id) = this.activate_configured_navigation(&key, Some(opened)) {
                            this.place_todo_item(id, &item, cx);
                        }
                    }
                    Err(error) => {
                        this.replace_dialog(Some(Dialog::notice(
                            "Could not open TODO item".into(),
                            error.to_string(),
                        )));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn place_todo_item(
        &mut self,
        id: crate::state::documents::DocumentId,
        item: &TodoItem,
        cx: &mut Context<Self>,
    ) {
        let Some(buffer) = self.documents.get(id).and_then(|doc| doc.buffer.as_ref()) else {
            return;
        };
        let row = item.line.min(buffer.line_count() - 1);
        let column = item
            .column
            .min(buffer.line(row).map_or(0, |line| line.len_bytes()));
        self.place_navigation(id, buffer.line_to_byte(row) + column, cx);
        self.notify_selection_changed(cx);
    }

    pub(crate) fn todo_empty_message(&self) -> String {
        let panel = &self.todo_window;
        if let Some(error) = &panel.error {
            format!("Could not scan the project: {error}")
        } else if self.power_save() {
            "Paused in Power Save Mode".into()
        } else if !panel.started || panel.task.is_some() {
            "Scanning the project…".into()
        } else {
            match panel.scope {
                ScopeRef::BuiltIn(BuiltIn::CurrentFile) => "No TODO items in this file",
                ScopeRef::BuiltIn(BuiltIn::ChangedFiles) => "No TODO items in changed files",
                _ => "No TODO items",
            }
            .into()
        }
    }

    fn todo_scope_button(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let name = match &self.todo_window.scope {
            ScopeRef::User(name) => Some(name.as_str()),
            ScopeRef::BuiltIn(
                BuiltIn::ProjectFiles | BuiltIn::CurrentFile | BuiltIn::ChangedFiles,
            ) => None,
            ScopeRef::BuiltIn(scope) => Some(scope.label()),
        };
        let bounds = Rc::new(Cell::<Bounds<Pixels>>::default());
        let anchor = bounds.clone();
        let label = StyledText::new(name.unwrap_or("Scope…").to_owned());
        #[cfg(test)]
        crate::todo_window_tests::observe_scope_label(label.layout().clone());
        crate::problems_window::header_button("todo-scope", name.is_some(), a)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus_tool_window(ToolWindowId::Todo, window, cx);
                this.open_scope_picker(
                    Site::Todo,
                    anchor.get(),
                    this.todo_window.scope.clone(),
                    window,
                    cx,
                );
            }))
            .child(
                div()
                    .debug_selector(|| "todo-scope-label".into())
                    .max_w(length(a.scales.metric.breadcrumbs_crumb_max_width))
                    .truncate()
                    .child(label),
            )
            .child(
                canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {})
                    .absolute()
                    .top(length(a.scales.space.step_0))
                    .left(length(a.scales.space.step_0))
                    .size_full(),
            )
    }

    pub(crate) fn todo_window_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let c = &a.theme.color;
        let s = &a.scales;
        let panel = &self.todo_window;
        let paused = self.power_save();
        let rows = panel.model.tree.len();
        div()
            .debug_selector(|| "todo-window".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h(length(s.space.step_0))
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .h(length(s.metric.dock_tabstrip_height))
                    .px(length(s.metric.dock_tab_padding_x))
                    .gap(length(s.space.step_1))
                    .border_b(length(s.border.hairline))
                    .border_color(color(c.border_subtle))
                    .bg(color(c.surface_chrome))
                    .text_size(length(s.typography.ui_sm.size))
                    .children(
                        [
                            (BuiltIn::ProjectFiles, "todo-project", "Project"),
                            (BuiltIn::CurrentFile, "todo-current-file", "Current File"),
                            (BuiltIn::ChangedFiles, "todo-changed-files", "Changed Files"),
                        ]
                        .into_iter()
                        .filter(|(scope, _, _)| {
                            *scope != BuiltIn::ChangedFiles
                                || matches!(self.git.state.repo, Repo::Ready(_))
                        })
                        .map(|(scope, id, title)| {
                            let selected = ScopeRef::BuiltIn(scope) == panel.scope;
                            crate::problems_window::header_button(id, selected, a)
                                .child(title)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.focus_tool_window(ToolWindowId::Todo, window, cx);
                                    this.set_todo_scope(ScopeRef::BuiltIn(scope), cx);
                                }))
                        }),
                    )
                    .child(self.todo_scope_button(a, cx))
                    .when(paused, |header| {
                        header.child(
                            div()
                                .debug_selector(|| "todo-power-save".into())
                                .ml_auto()
                                .truncate()
                                .text_color(color(c.text_muted))
                                .child("Paused in Power Save Mode"),
                        )
                    }),
            )
            .when(rows == 0, |el| {
                let target = if panel.error.is_some() {
                    "todo-scan-error"
                } else {
                    "todo-empty"
                };
                el.child(
                    div()
                        .debug_selector(move || target.into())
                        .flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .text_color(color(c.text_muted))
                        .child(self.todo_empty_message()),
                )
            })
            .when(rows > 0, |el| {
                el.child(
                    uniform_list(
                        "todo-list",
                        rows,
                        cx.processor(|this, range: Range<usize>, _, cx| {
                            range.map(|index| this.todo_row(index, cx)).collect()
                        }),
                    )
                    .debug_selector(|| "todo-list".into())
                    .flex_1()
                    .min_h(length(s.space.step_0))
                    .w_full()
                    .track_scroll(&panel.scroll),
                )
            })
            .when_some(self.perf_todo_tree_paint(rows), |el, paint| {
                el.relative().child(paint)
            })
            .into_any_element()
    }

    fn todo_row(&self, index: usize, cx: &Context<Self>) -> Stateful<Div> {
        let a = cx.global::<ThemeAdapter>();
        let c = &a.theme.color;
        let s = &a.scales;
        let tree = &self.todo_window.model.tree;
        let row = &tree.rows()[index];
        let key = row.key.clone();
        let selected = tree.selected() == Some(&key);
        let el = div()
            .id(("todo-row", index))
            .debug_selector(move || format!("todo-row-{index}"))
            .flex()
            .items_center()
            .h(length(s.metric.tree_row_height))
            .w_full()
            .pl(length(
                s.metric.dock_tab_padding_x + row.depth as f32 * s.metric.tree_indent,
            ))
            .pr(length(s.metric.dock_tab_padding_x))
            .gap(length(s.space.step_2))
            .when(selected, |el| el.bg(color(c.fill_selected)))
            .when(!selected, |el| el.hover(|el| el.bg(color(c.fill_hover))));
        let el = match tree.get(&key).expect("visible TODO row") {
            Row::File { path, count } => {
                let toggle = key.clone();
                el.child(
                    div()
                        .id(("todo-disclosure", index))
                        .flex()
                        .h_full()
                        .w(length(s.metric.tree_chevron_box))
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .cursor_pointer()
                        .child(
                            svg()
                                .path(if row.expanded {
                                    "icons/chevron-down.svg"
                                } else {
                                    "icons/chevron-right.svg"
                                })
                                .size(length(s.metric.icon_sm))
                                .text_color(color(c.text_secondary)),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select_todo_row(&toggle, window, cx);
                            this.activate_todo_row(&toggle, window, cx);
                            cx.stop_propagation();
                        })),
                )
                .child(
                    div()
                        .truncate()
                        .child(crate::state::label::single_line(&path.to_string_lossy())),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(color(c.text_secondary))
                        .child(format!("({count})")),
                )
            }
            Row::Hit(item) => {
                let text = crate::state::label::single_line(&item.text);
                let split = text
                    .split_once(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
                    .map_or(text.len(), |(marker, _)| marker.len());
                let (marker, detail) = text.split_at(split);
                el.child(
                    div()
                        .flex_shrink_0()
                        .text_color(color(c.text_secondary))
                        .child(format!("{}:", item.line + 1)),
                )
                .child(
                    div()
                        .flex()
                        .min_w(length(s.space.step_0))
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(color(c.todo_marker))
                                .child(marker.to_owned()),
                        )
                        .child(
                            div()
                                .min_w(length(s.space.step_0))
                                .truncate()
                                .child(detail.to_owned()),
                        ),
                )
            }
        };
        el.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            this.select_todo_row(&key, window, cx);
            if event.click_count() == 2 {
                this.activate_todo_row(&key, window, cx);
            }
        }))
    }

    fn select_todo_row(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_tool_window(ToolWindowId::Todo, window, cx);
        self.todo_window.model.tree.select(Some(key.clone()));
        cx.notify();
    }
}
