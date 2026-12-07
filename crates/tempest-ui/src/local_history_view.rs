//! Local History in the editor area, backed by the shared diff pane.
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    io,
    ops::Range,
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::SystemTime,
};

use futures::channel::oneshot;
use gpui::{
    Context, Div, InteractiveElement as _, IntoElement as _, MouseButton, MouseDownEvent,
    ParentElement as _, Stateful, StatefulInteractiveElement as _, Styled as _, Task,
    UniformListScrollHandle, Window, div, prelude::FluentBuilder as _, svg, uniform_list,
};
use tempest_history::{EventKind, FileRevision, ProjectHistory};
use tempest_lsp::code_action::EditSource;
use tempest_project::DocumentKey;
use tempest_text::{Buffer, Change, EditCommand, EditKind, Selection, SelectionSet};

use crate::{
    actions,
    foundation::Foundation,
    owned_popup::Owned,
    refactor::{HistoryMark, Origin},
    state::{
        actions::{ActionContext, ActionId},
        dialog::Dialog,
        documents::DocumentId,
        focus::FocusRegion,
        git_markers::normalize_crlf,
        git_view::{DiffRows, GitView},
        line_input::LineInput,
        local_history::{
            Block, FolderFile, HistoryTab, Row, Scope, Select, Status, change_block,
            checkpoint_files, file_rows, fold_content, folder_rows, time_label, track,
        },
        popup::Popup,
        refactor::{EditPlan, PlanError, Sources, Target, resolve_bytes},
        tooltip::Content,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Address {
    row: usize,
    child: Option<usize>,
}

struct Expansion {
    row: usize,
    first_child: usize,
    end: usize,
}

enum RowSelection {
    Preferred(Select),
    OpenGroup(u64),
    GroupFile { group: u64, path: PathBuf },
}

impl Address {
    fn parent(row: usize) -> Self {
        Self { row, child: None }
    }

    fn revision(self, rows: &[Row]) -> Option<&FileRevision> {
        match rows.get(self.row)? {
            Row::Revision { revision } => Some(revision),
            Row::Saves { revisions, .. } => revisions.get(self.child.unwrap_or(0)),
            Row::Group { files, .. } => files.get(self.child?)?.revision.as_ref(),
            Row::Label { .. } => None,
        }
    }

    fn file(self, rows: &[Row]) -> Option<&FolderFile> {
        match rows.get(self.row)? {
            Row::Group { files, .. } => files.get(self.child?),
            _ => None,
        }
    }

    fn selectable(self, rows: &[Row]) -> bool {
        rows.get(self.row).is_some_and(|row| match row {
            Row::Group { .. } => self.child.is_none() || self.file(rows).is_some(),
            _ => self.revision(rows).is_some(),
        })
    }
}

#[derive(Clone, PartialEq, Eq)]
struct DiffRequest {
    path: PathBuf,
    revision: u64,
    after: Option<u64>,
    source: HistorySource,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct HistorySource {
    open: Option<(DocumentId, u64)>,
    saved: u64,
    worktree: u64,
    workspace: u64,
}

struct SelectionHistory {
    current: Arc<str>,
    lines: Range<u32>,
    revisions: HashMap<u64, Range<u32>>,
}

impl SelectionHistory {
    fn block(&self, revision: u64) -> Block {
        Block {
            left: self.revisions[&revision].clone(),
            right: self.lines.clone(),
        }
    }
}

struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
struct HistoryFilter {
    query: String,
    preview: Option<String>,
    source: Option<Arc<[Row]>>,
    task: Option<(Task<()>, CancelOnDrop)>,
    stamp: u64,
}

impl HistoryFilter {
    fn cancel(&mut self) {
        self.task = None;
        self.stamp += 1;
    }
}

#[derive(Clone)]
pub(crate) struct ComparedText {
    pub(crate) revision: Arc<str>,
    pub(crate) current: Arc<str>,
    pub(crate) missing: bool,
    pub(crate) after: Option<Arc<str>>,
}

pub(crate) struct RevertTarget {
    pub(crate) path: PathBuf,
    pub(crate) source: Option<(DocumentId, u64)>,
    pub(crate) text: ComparedText,
    pub(crate) block: Option<Block>,
}

#[derive(Default)]
pub(crate) struct HistoryUi {
    store: Option<Arc<ProjectHistory>>,
    activation: u64,
    preferred: Option<Select>,
    recent_group: Option<u64>,
    task: Option<Task<()>>,
    operation: Option<Task<()>>,
    request: Option<DiffRequest>,
    comparison: Option<ComparedText>,
    selection_source: Option<HistorySource>,
    selection_history: Option<SelectionHistory>,
    selection_tracking: Option<CancelOnDrop>,
    filter: HistoryFilter,
    pub(crate) stamp: u64,
    child: Option<usize>,
    expanded: BTreeSet<usize>,
    visible: Vec<Expansion>,
    pub(crate) scroll: UniformListScrollHandle,
    #[cfg(test)]
    pub(crate) shaped: std::rc::Rc<std::cell::RefCell<BTreeSet<usize>>>,
}

impl HistoryUi {
    #[cfg(test)]
    pub(crate) fn selection_cancel_flag(&self) -> Option<Arc<AtomicBool>> {
        Some(self.selection_tracking.as_ref()?.0.clone())
    }

    fn selection(&self, tab: &HistoryTab) -> Option<Address> {
        Some(Address {
            row: tab.selected?,
            child: self.child,
        })
    }

    fn preferred_selection(&self, tab: &HistoryTab) -> Option<RowSelection> {
        let address = self.selection(tab)?;
        let select = match &tab.rows[address.row] {
            Row::Group { group, .. } => {
                if let Some(file) = address.file(&tab.rows) {
                    return Some(RowSelection::GroupFile {
                        group: *group,
                        path: file.path.clone(),
                    });
                }
                Select::Group(*group)
            }
            _ => Select::Revision(address.revision(&tab.rows)?.revision.id),
        };
        Some(RowSelection::Preferred(select))
    }

    fn set_rows(&mut self, tab: &mut HistoryTab, rows: Vec<Row>, preferred: Option<&RowSelection>) {
        tab.rows = rows;
        self.expanded.clear();
        let selected = initial_selection(&tab.rows, preferred);
        tab.selected = selected.map(|address| address.row);
        self.child = selected.and_then(|address| address.child);
        tab.status = if selected.is_some() {
            Status::Ready
        } else {
            Status::Empty
        };
        if let Some(address) = selected {
            let expand_group = matches!(
                (preferred, &tab.rows[address.row]),
                (Some(RowSelection::OpenGroup(requested)), Row::Group { group, files, .. })
                    if requested == group && !files.is_empty()
            );
            if address.child.is_some() || expand_group {
                self.expanded.insert(address.row);
            }
        }
        self.rebuild_visible_rows(&tab.rows);
        if let Some(address) = selected {
            self.scroll
                .scroll_to_item(self.visible_index(address), gpui::ScrollStrategy::Nearest);
        }
    }

    fn rebuild_visible_rows(&mut self, rows: &[Row]) {
        self.visible.clear();
        let mut extra = 0;
        for &row in &self.expanded {
            let first_child = row + extra + 1;
            let children = rows[row].child_count();
            self.visible.push(Expansion {
                row,
                first_child,
                end: first_child + children,
            });
            extra += children;
        }
    }

    fn visible_count(&self, parents: usize) -> usize {
        parents
            + self
                .visible
                .last()
                .map_or(0, |group| group.end - group.row - 1)
    }

    fn visible_address(&self, index: usize) -> Address {
        let previous = self
            .visible
            .partition_point(|group| group.first_child <= index);
        let Some(group) = previous.checked_sub(1).map(|index| &self.visible[index]) else {
            return Address::parent(index);
        };
        if index < group.end {
            Address {
                row: group.row,
                child: Some(index - group.first_child),
            }
        } else {
            Address::parent(index - (group.end - group.row - 1))
        }
    }

    fn visible_index(&self, address: Address) -> usize {
        match self
            .visible
            .binary_search_by_key(&address.row, |group| group.row)
        {
            Ok(group) => {
                let first_child = self.visible[group].first_child;
                address
                    .child
                    .map_or(first_child - 1, |child| first_child + child)
            }
            Err(0) => address.row,
            Err(previous) => {
                let group = &self.visible[previous - 1];
                address.row + group.end - group.row - 1
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expanding_fifty_thousand_files_does_not_materialize_each_row() {
        let files = (0..50_000)
            .map(|index| FolderFile {
                path: format!("{index}.txt").into(),
                revision: None,
                deleted: false,
                after: None,
            })
            .collect();
        let rows = [Row::Group {
            at_ms: 0,
            group: 1,
            kind: EventKind::External,
            label: None,
            files,
        }];
        let mut ui = HistoryUi::default();
        ui.expanded.insert(0);
        ui.rebuild_visible_rows(&rows);
        assert_eq!(
            ui.visible.len(),
            1,
            "one group should need one expansion entry"
        );
        let last = Address {
            row: 0,
            child: Some(49_999),
        };
        assert_eq!(ui.visible_count(rows.len()), 50_001);
        assert_eq!(ui.visible_address(50_000), last);
        assert_eq!(ui.visible_index(last), 50_000);
    }
}

impl Foundation {
    pub(crate) fn open_local_history_tab(
        &mut self,
        scope: Scope,
        select: Option<Select>,
        cx: &mut Context<Self>,
    ) -> Option<DocumentId> {
        let root = self.canonical_file_operation_root.as_ref()?;
        let recorder = self.history_recorder()?;
        if recorder.history().root() != root {
            return None;
        }
        let relative = match &scope {
            Scope::Folder(path) if path.as_os_str().is_empty() || file_relative(path) => path,
            Scope::File(path) | Scope::Selection { path, .. } if file_relative(path) => path,
            _ => return None,
        };
        let path = root.join(relative);
        self.commit_composition();
        self.flush_pending_command(cx);
        self.break_edit_run();
        let selection = matches!(scope, Scope::Selection { .. });
        let id = self
            .documents
            .open_view(path.clone(), GitView::History(HistoryTab::new(scope, path)));
        if selection {
            for (&other, ui) in &mut self.diff.tabs {
                if other != id && ui.history.selection_tracking.take().is_some() {
                    ui.history.task = None;
                    ui.history.activation = 0;
                    ui.history.stamp += 1;
                }
            }
        }
        let ui = &mut self.diff.tabs.entry(id).or_default().history;
        let recent_group = match select {
            Some(Select::RecentGroup(group)) => Some(group),
            _ => None,
        };
        if ui.recent_group != recent_group {
            ui.activation = 0;
            ui.recent_group = recent_group;
        }
        ui.preferred = select;
        self.ensure_active_tab_visible();
        self.sync_local_history_tab(cx);
        cx.notify();
        Some(id)
    }

    pub(crate) fn sync_local_history_tab(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.documents.active() else {
            return;
        };
        let Some(tab) = doc.local_history() else {
            return;
        };
        if self.diff_ui(doc.id).is_some_and(|ui| ui.perf) {
            return;
        }
        if self.refactor.applying {
            return;
        }
        let Some(recorder) = self.history_recorder() else {
            return;
        };
        let store = recorder.history();
        if self.canonical_file_operation_root.as_deref() != Some(store.root()) {
            return;
        }
        let id = doc.id;
        let activation = doc.last_activation;
        let selection_source = matches!(tab.scope, Scope::Selection { .. })
            .then(|| self.history_source(&tab.diff.path));
        let editing_filter = self.owned_popup() == Some(&Owned::HistoryFilter(id));
        let ui = &mut self.diff.tabs.entry(id).or_default().history;
        if ui.preferred.is_some()
            || ui.activation != activation
            || ui.selection_source != selection_source
            || ui
                .store
                .as_ref()
                .is_none_or(|old| !Arc::ptr_eq(old, &store))
        {
            let preferred = ui
                .preferred
                .take()
                .map(|select| match select {
                    Select::Group(group) | Select::RecentGroup(group) => {
                        RowSelection::OpenGroup(group)
                    }
                    _ => RowSelection::Preferred(select),
                })
                .or_else(|| ui.preferred_selection(tab));
            self.load_local_history_rows(id, activation, tab.scope.clone(), store, preferred, cx);
        } else {
            if !editing_filter && ui.filter.query != tab.filter {
                self.sync_history_filter(id, tab.filter.clone(), cx);
            }
            self.sync_local_history_diff(id, cx);
        }
    }

    fn load_local_history_rows(
        &mut self,
        id: DocumentId,
        activation: u64,
        scope: Scope,
        store: Arc<ProjectHistory>,
        preferred: Option<RowSelection>,
        cx: &mut Context<Self>,
    ) {
        let selection_source = matches!(scope, Scope::Selection { .. })
            .then(|| self.history_source(&self.documents.get(id).unwrap().path));
        let selection_buffer =
            selection_source.and_then(|source| self.history_dirty_buffer(source));
        let ui = &mut self.diff.tabs.get_mut(&id).unwrap().history;
        ui.activation = activation;
        ui.store = Some(store.clone());
        ui.request = None;
        ui.comparison = None;
        ui.selection_source = selection_source;
        ui.selection_history = None;
        let cancelled = selection_source.map(|_| Arc::new(AtomicBool::new(false)));
        ui.selection_tracking = cancelled.clone().map(CancelOnDrop);
        ui.filter.cancel();
        ui.filter.query.clear();
        ui.filter.source = None;
        ui.stamp += 1;
        let stamp = ui.stamp;
        let tab = self
            .documents
            .get_mut(id)
            .unwrap()
            .local_history_mut()
            .unwrap();
        tab.status = Status::Loading;
        tab.diff.content = None;
        let executor = cx.background_executor().clone();
        let recent_group = ui.recent_group;
        let work = executor.clone().spawn(async move {
            let result = match scope {
                Scope::File(path) => {
                    let revisions = store.revisions(&path).map_err(|error| error.to_string())?;
                    if revisions.is_empty() {
                        return Ok(Some((Vec::new(), None, Arc::default())));
                    }
                    let events = store.events().map_err(|error| error.to_string())?;
                    Ok(Some((file_rows(&revisions, &events), None)))
                }
                Scope::Folder(path) => {
                    let events = store.events().map_err(|error| error.to_string())?;
                    let mut rows = folder_rows(&events, &path);
                    if let Some(group) = recent_group
                        && let Some(Row::Group { kind, files, .. }) = rows
                            .iter_mut()
                            .find(|row| matches!(row, Row::Group { group: id, .. } if *id == group))
                    {
                        match kind {
                            EventKind::Label => *files = checkpoint_files(&events, group),
                            _ => {
                                // Each external edit opens as before -> after; deletions keep
                                // their last revision so they can be restored.
                                let external: HashSet<_> = events
                                    .iter()
                                    .filter(|event| {
                                        event.group == group && event.kind == EventKind::External
                                    })
                                    .filter_map(|event| event.path.clone())
                                    .collect();
                                let mut before: HashMap<_, _> = checkpoint_files(&events, group)
                                    .into_iter()
                                    .map(|file| (file.path, file.revision))
                                    .collect();
                                for file in files {
                                    if file.deleted || !external.contains(&file.path) {
                                        continue;
                                    }
                                    let Some(after) = file.revision.take() else {
                                        continue;
                                    };
                                    file.revision = before.remove(&file.path).flatten();
                                    file.after = Some(after);
                                }
                            }
                        }
                    }
                    Ok(Some((rows, None)))
                }
                Scope::Selection { path, lines } => {
                    debug_assert!(!executor.is_main_thread());
                    track_history(&store, &path, selection_buffer, lines, &cancelled.unwrap())
                        .map(|result| result.map(|(rows, tracked)| (rows, Some(tracked))))
                }
            }?;
            Ok::<_, String>(result.map(|(rows, tracked)| {
                let source = Arc::from(rows.clone());
                (rows, tracked, source)
            }))
        });
        ui.task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                let Some(ui) = this.diff.tabs.get_mut(&id) else {
                    return;
                };
                let ui = &mut ui.history;
                if ui.stamp != stamp {
                    return;
                }
                ui.task = None;
                ui.selection_tracking = None;
                let Some(tab) = this
                    .documents
                    .get_mut(id)
                    .and_then(|doc| doc.local_history_mut())
                else {
                    return;
                };
                match result {
                    Ok(Some((rows, tracked, source))) => {
                        ui.selection_history = tracked;
                        ui.filter.source = Some(source);
                        ui.set_rows(tab, rows, preferred.as_ref());
                    }
                    Ok(None) => return,
                    Err(error) => {
                        ui.expanded.clear();
                        ui.rebuild_visible_rows(&tab.rows);
                        tab.selected = None;
                        ui.child = None;
                        tab.status = Status::Failed(format!("Could not read history: {error}"));
                    }
                }
                cx.notify();
            });
        }));
    }

    fn sync_local_history_diff(&mut self, id: DocumentId, cx: &mut Context<Self>) {
        let Some(tab) = self.documents.get(id).and_then(|doc| doc.local_history()) else {
            return;
        };
        if !matches!(tab.status, Status::Ready | Status::NoMatches) {
            return;
        }
        let ui = &self.diff.tabs[&id].history;
        let address = ui.selection(tab);
        let Some(revision) = address.and_then(|row| row.revision(&tab.rows)) else {
            let ui = self.diff.tabs.get_mut(&id).unwrap();
            if ui.history.request.take().is_some() {
                ui.history.stamp += 1;
                ui.history.task = None;
                ui.history.comparison = None;
                ui.change = None;
                self.documents
                    .get_mut(id)
                    .unwrap()
                    .diff_mut()
                    .unwrap()
                    .content = None;
            }
            return;
        };
        let store = ui.store.as_ref().unwrap();
        let path = match &tab.scope {
            Scope::Folder(_) => store.root().join(&revision.path),
            _ => tab.diff.path.clone(),
        };
        let source = self.history_source(&path);
        let after = address
            .and_then(|row| row.file(&tab.rows))
            .and_then(|file| file.after.clone());
        let request = DiffRequest {
            path: path.clone(),
            revision: revision.revision.id,
            after: after.as_ref().map(|revision| revision.revision.id),
            source,
        };
        if ui.request.as_ref() == Some(&request) {
            return;
        }
        let store = store.clone();
        let revision = revision.clone();
        let selection = ui
            .selection_history
            .as_ref()
            .map(|tracked| (tracked.current.clone(), tracked.block(revision.revision.id)));
        let buffer = selection
            .is_none()
            .then(|| self.history_dirty_buffer(source))
            .flatten();
        let ui = self.diff.tabs.get_mut(&id).unwrap();
        ui.change = None;
        let ui = &mut ui.history;
        ui.request = Some(request);
        ui.comparison = None;
        ui.stamp += 1;
        let stamp = ui.stamp;
        let diff = self.documents.get_mut(id).unwrap().diff_mut().unwrap();
        diff.path = path.clone();
        diff.content = None;
        let work = cx
            .background_executor()
            .spawn(async move { compare(&store, &path, &revision, after, buffer, selection) });
        ui.task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_local_history_diff(id, stamp, result, cx)
            });
        }));
    }

    pub(crate) fn finish_local_history_diff(
        &mut self,
        id: DocumentId,
        stamp: u64,
        result: Result<(Arc<DiffRows>, ComparedText), String>,
        cx: &mut Context<Self>,
    ) {
        let Some(ui) = self.diff.tabs.get_mut(&id).map(|ui| &mut ui.history) else {
            return;
        };
        if ui.stamp != stamp {
            return;
        }
        ui.task = None;
        let Some(tab) = self
            .documents
            .get_mut(id)
            .and_then(|doc| doc.local_history_mut())
        else {
            return;
        };
        tab.diff.content = Some(result.map(|(rows, text)| {
            ui.comparison = Some(text);
            rows
        }));
        cx.notify();
    }

    fn pick_local_history_row(&mut self, id: DocumentId, address: Address, cx: &mut Context<Self>) {
        let Some(tab) = self
            .documents
            .get_mut(id)
            .and_then(|doc| doc.local_history_mut())
        else {
            return;
        };
        if tab.status != Status::Ready || !address.selectable(&tab.rows) {
            return;
        }
        tab.selected = Some(address.row);
        let ui = &mut self.diff.tabs.get_mut(&id).unwrap().history;
        ui.child = address.child;
        if ui.request.is_none() && matches!(tab.rows[address.row], Row::Group { .. }) {
            ui.stamp += 1;
        }
        self.sync_local_history_diff(id, cx);
        cx.notify();
    }

    fn move_local_history_selection(&mut self, down: bool, cx: &mut Context<Self>) {
        if !self.editor_focused() || self.popup.is_some() {
            cx.propagate();
            return;
        }
        self.step_local_history_selection(down, cx);
    }

    fn step_local_history_selection(&mut self, down: bool, cx: &mut Context<Self>) {
        let Some((id, tab)) = self
            .documents
            .active()
            .and_then(|doc| Some((doc.id, doc.local_history()?)))
        else {
            cx.propagate();
            return;
        };
        let Some(ui) = self.diff_ui(id).map(|ui| &ui.history) else {
            return;
        };
        let Some(selected) = ui.selection(tab).filter(|_| tab.status == Status::Ready) else {
            return;
        };

        let current = ui.visible_index(selected);
        let count = ui.visible_count(tab.rows.len());
        let selectable = |index| {
            let address = ui.visible_address(index);
            address.selectable(&tab.rows).then_some((index, address))
        };
        let next = if down {
            (current + 1..count).find_map(selectable)
        } else {
            (0..current).rev().find_map(selectable)
        };
        if let Some((index, address)) = next {
            ui.scroll
                .scroll_to_item(index, gpui::ScrollStrategy::Nearest);
            self.pick_local_history_row(id, address, cx);
        }
    }

    fn toggle_history_group(&mut self, id: DocumentId, row: usize, cx: &mut Context<Self>) {
        let tab = self.documents.get(id).unwrap().local_history().unwrap();
        let ui = &mut self.diff.tabs.get_mut(&id).unwrap().history;
        let collapsed = ui.expanded.remove(&row);
        if !collapsed {
            ui.expanded.insert(row);
        }
        ui.rebuild_visible_rows(&tab.rows);
        if collapsed && tab.selected == Some(row) && matches!(tab.rows[row], Row::Group { .. }) {
            self.pick_local_history_row(id, Address::parent(row), cx);
        }
        cx.notify();
    }

    pub(crate) fn select_history_scene_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(doc) = self.documents.active() else {
            return;
        };
        let Some(tab) = doc
            .local_history()
            .filter(|tab| tab.status == Status::Ready)
        else {
            return;
        };
        let id = doc.id;
        let Some((row, child)) = tab.rows.iter().enumerate().find_map(|(row, item)| {
            let Row::Group { files, .. } = item else {
                return None;
            };
            let child = files
                .iter()
                .position(|file| file.deleted && file.path == path)?;
            Some((row, child))
        }) else {
            return;
        };
        let address = Address {
            row,
            child: Some(child),
        };
        let ui = &mut self.diff.tabs.get_mut(&id).unwrap().history;
        if ui.expanded.insert(row) {
            ui.rebuild_visible_rows(&tab.rows);
        }
        if ui.selection(tab) != Some(address) {
            self.pick_local_history_row(id, address, cx);
        }
    }

    pub(crate) fn local_history_view(
        &self,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let doc = self.documents.active()?;
        let tab = doc.local_history()?;
        let ui = self.diff_ui(doc.id)?;
        let address = ui.history.selection(tab);
        let (path, folder) = match &tab.scope {
            Scope::File(path) | Scope::Selection { path, .. } => (path.as_path(), false),
            Scope::Folder(path) => (
                address
                    .and_then(|address| address.file(&tab.rows))
                    .map_or(path.as_path(), |file| &file.path),
                true,
            ),
        };
        let selection = matches!(tab.scope, Scope::Selection { .. });
        let s = &a.scales;
        let c = &a.theme.color;
        let message = match &tab.status {
            Status::Loading => Some("Loading history…"),
            Status::Empty if folder => Some("No history for this folder yet"),
            Status::Empty if selection => Some("No changes in the selected lines yet"),
            Status::Empty => Some("No history for this file yet"),
            Status::NoMatches => Some("No revision contains this text"),
            Status::Failed(error) => Some(error.as_str()),
            Status::Ready => None,
        };
        let count = ui.history.visible_count(tab.rows.len());
        let id = doc.id;
        let stamp = ui.history.stamp;
        let can_revert = self.can_revert_history(id);
        let can_restore = self.can_restore_history(id);
        let group = tab.status == Status::Ready
            && address.is_some_and(|address| {
                address.child.is_none()
                    && matches!(&tab.rows[address.row], Row::Group { kind, files, .. }
                    if *kind != EventKind::Label && !files.is_empty())
            });
        let can_revert_group = group && self.history_write_available(&ui.history);
        let now = now_ms();
        let list = div()
            .id("local-history-revisions")
            .w(length(s.metric.history_list_width))
            .flex_shrink_0()
            .h_full()
            .flex()
            .flex_col()
            .border_r(length(s.border.hairline))
            .border_color(color(c.border_subtle))
            .bg(color(c.surface_chrome))
            .text_size(length(s.typography.ui_sm.size))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(length(s.metric.diff_header_height))
                    .px(length(s.space.step_2))
                    .flex_shrink_0()
                    .border_b(length(s.border.hairline))
                    .border_color(color(c.border_subtle))
                    .child(if folder { "Change Groups" } else { "Revisions" })
                    .when(can_restore, |el| {
                        el.child(
                            super::diff_button("history-restore-file", "Restore", true, a)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.revert_folder_history(id, stamp, true, cx);
                                    cx.stop_propagation();
                                })),
                        )
                    })
                    .when(group, |el| {
                        el.child(
                            super::diff_button(
                                "history-revert-group",
                                "Revert Group",
                                can_revert_group,
                                a,
                            )
                            .when(can_revert_group, |el| {
                                el.on_click(cx.listener(move |this, _, _, cx| {
                                    this.revert_folder_history(id, stamp, false, cx);
                                    cx.stop_propagation();
                                }))
                            }),
                        )
                    })
                    .when(
                        !can_restore
                            && (!folder || address.is_some_and(|address| address.child.is_some())),
                        |el| {
                            el.child(
                                super::diff_button(
                                    "history-revert-revision",
                                    if selection {
                                        "Revert Selection"
                                    } else {
                                        "Revert to This Revision"
                                    },
                                    can_revert,
                                    a,
                                )
                                .when(can_revert, |el| {
                                    el.on_click(cx.listener(move |this, _, _, cx| {
                                        this.revert_history_revision(id, stamp, None, cx);
                                        cx.stop_propagation();
                                    }))
                                }),
                            )
                        },
                    ),
            )
            .child(self.render_history_filter(doc.id, &tab.filter, a, cx))
            .when_some(message, |el, message| {
                let message = message.to_owned();
                el.child(
                    div()
                        .debug_selector({
                            let message = message.clone();
                            move || message.clone()
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_1()
                        .px(length(s.space.step_2))
                        .text_color(color(c.text_muted))
                        .child(message),
                )
            })
            .when(message.is_none(), |el| {
                el.child(
                    uniform_list(
                        "history-list",
                        count,
                        cx.processor(move |this, range: Range<usize>, _, cx| {
                            let Some(tab) =
                                this.documents.get(id).and_then(|doc| doc.local_history())
                            else {
                                return Vec::new();
                            };
                            let Some(ui) = this.diff_ui(id).map(|ui| &ui.history) else {
                                return Vec::new();
                            };
                            range
                                .take_while(|&index| index < ui.visible_count(tab.rows.len()))
                                .map(|index| {
                                    let address = ui.visible_address(index);
                                    #[cfg(test)]
                                    ui.shaped.borrow_mut().insert(index);
                                    history_row(id, index, address, tab, ui, now, cx)
                                })
                                .collect()
                        }),
                    )
                    .debug_selector(|| "history-list".into())
                    .flex_1()
                    .min_h(length(s.space.step_0))
                    .w_full()
                    .track_scroll(&ui.history.scroll),
                )
            })
            .when(ui.perf && message.is_none(), |el| {
                el.relative().child(crate::measurement::history_list_paint(
                    count,
                    ui.history.scroll.clone(),
                ))
            });
        Some(
            div()
                .id("local-history")
                .debug_selector(|| "local-history".into())
                .size_full()
                .flex()
                .overflow_hidden()
                .child(list)
                .child(div().flex_1().min_w(length(s.space.step_0)).h_full().child(
                    self.diff_pane(
                        &tab.diff,
                        ui,
                        path,
                        if message.is_some() {
                            ""
                        } else if folder && address.is_some_and(|a| a.revision(&tab.rows).is_none())
                        {
                            if address.is_some_and(|a| matches!(&tab.rows[a.row],
                                Row::Group { kind: EventKind::Label, files, .. } if files.is_empty()))
                            {
                                "No file revisions at this label"
                            } else if address.is_some_and(|a| a.child.is_none()) {
                                "Select a file to see its changes"
                            } else {
                                "No stored content for this change"
                            }
                        } else {
                            "Loading diff…"
                        },
                        can_revert.then(|| super::ChangeControl::Rows(history_change_controls(id, stamp, cx))),
                        cx,
                    ),
                )),
        )
    }
}

fn file_relative(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

fn initial_selection(rows: &[Row], preferred: Option<&RowSelection>) -> Option<Address> {
    let matches = |revision: &FileRevision| match preferred {
        Some(RowSelection::Preferred(Select::Revision(id))) => revision.revision.id == *id,
        Some(RowSelection::Preferred(Select::Group(group))) => revision.group == Some(*group),
        _ => false,
    };
    if preferred.is_some() {
        for (row, item) in rows.iter().enumerate() {
            match item {
                Row::Revision { revision } if matches(revision) => {
                    return Some(Address::parent(row));
                }
                Row::Saves { revisions, .. } => {
                    if let Some(index) = revisions.iter().position(matches) {
                        return Some(Address {
                            row,
                            child: (index != 0).then_some(index),
                        });
                    }
                }
                Row::Group {
                    group, files, kind, ..
                } => {
                    let child = match preferred {
                        Some(RowSelection::OpenGroup(id))
                            if group == id
                                && *kind == EventKind::External
                                && files.len() == 1
                                && files[0].after.is_some() =>
                        {
                            Some(0)
                        }
                        Some(
                            RowSelection::Preferred(Select::Group(id))
                            | RowSelection::OpenGroup(id),
                        ) if group == id => {
                            return Some(Address::parent(row));
                        }
                        Some(RowSelection::GroupFile { group: id, path }) if group == id => {
                            files.iter().position(|file| &file.path == path)
                        }
                        Some(RowSelection::Preferred(Select::Revision(_))) => files
                            .iter()
                            .position(|file| file.revision.as_ref().is_some_and(matches)),
                        _ => None,
                    };
                    if let Some(child) = child {
                        return Some(Address {
                            row,
                            child: Some(child),
                        });
                    }
                }
                _ => {}
            }
        }
    }
    (0..rows.len())
        .map(Address::parent)
        .find(|address| address.selectable(rows))
}

fn compare(
    store: &ProjectHistory,
    path: &Path,
    revision: &FileRevision,
    after: Option<FileRevision>,
    buffer: Option<Buffer>,
    selection: Option<(Arc<str>, Block)>,
) -> Result<(Arc<DiffRows>, ComparedText), String> {
    if let Some((current, block)) = selection {
        let revision = revision_text(store, revision)?;
        let left = line_bytes(revision.as_bytes(), &block.left);
        let right = line_bytes(current.as_bytes(), &block.right);
        let rows = DiffRows::build(&revision.as_bytes()[left], &current.as_bytes()[right])?;
        return Ok((
            rows,
            ComparedText {
                revision,
                current,
                missing: false,
                after: None,
            },
        ));
    }
    let mut text = compared_text(store, path, revision, buffer)?;
    text.after = after
        .as_ref()
        .map(|after| revision_text(store, after))
        .transpose()?;
    let right = text.after.as_ref().unwrap_or(&text.current);
    let rows = DiffRows::build(text.revision.as_bytes(), right.as_bytes())?;
    Ok((rows, text))
}

fn track_history(
    store: &ProjectHistory,
    path: &Path,
    buffer: Option<Buffer>,
    mut lines: Range<u32>,
    cancelled: &AtomicBool,
) -> Result<Option<(Vec<Row>, SelectionHistory)>, String> {
    if cancelled.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let Some(current) = current_text(store, &store.root().join(path), buffer)? else {
        return Err("The selected file is missing.".into());
    };
    if current.contains('\0') {
        return Err("Binary files cannot be displayed as text.".into());
    }
    let mut newer = normalize_crlf(current.as_bytes()).into_owned();
    let line_count = newer.split_inclusive(|&byte| byte == b'\n').count() as u32;
    lines = lines.start.min(line_count)..lines.end.min(line_count);
    let current_lines = lines.clone();
    let mut revisions = HashMap::new();
    let mut rows = Vec::new();
    let mut revision: Option<FileRevision> = None;
    // The first comparison locates the selection in the newest stored revision.
    // Only a stored newer side has a row to add on subsequent comparisons.
    for older in store.revisions(path).map_err(|error| error.to_string())? {
        if cancelled.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let text = revision_text(store, &older)?;
        let previous = normalize_crlf(text.as_bytes()).into_owned();
        let (touched, older_lines) =
            track(lines.clone(), &tempest_diff::diff_lines(&previous, &newer));
        if touched && let Some(revision) = revision.take() {
            revisions.insert(revision.revision.id, lines);
            rows.push(Row::Revision { revision });
        }
        lines = older_lines;
        newer = previous;
        revision = Some(older);
    }
    Ok((!cancelled.load(Ordering::Relaxed)).then_some((
        rows,
        SelectionHistory {
            current,
            lines: current_lines,
            revisions,
        },
    )))
}

fn compared_text(
    store: &ProjectHistory,
    path: &Path,
    revision: &FileRevision,
    buffer: Option<Buffer>,
) -> Result<ComparedText, String> {
    let revision = revision_text(store, revision)?;
    let current = current_text(store, path, buffer)?;
    Ok(ComparedText {
        revision,
        missing: current.is_none(),
        after: None,
        current: current.unwrap_or_default(),
    })
}

fn revision_text(store: &ProjectHistory, revision: &FileRevision) -> Result<Arc<str>, String> {
    let bytes = store
        .content(&revision.object, revision.revision.len)
        .map_err(|error| format!("Could not read revision: {error}"))?;
    String::from_utf8(bytes)
        .map(Arc::from)
        .map_err(|error| error.to_string())
}

fn current_text(
    store: &ProjectHistory,
    path: &Path,
    buffer: Option<Buffer>,
) -> Result<Option<Arc<str>>, String> {
    if let Some(buffer) = buffer {
        return Ok(Some(Arc::from(buffer.serialize())));
    }
    let bytes = current_file(store.root(), path)
        .map_err(|error| format!("Could not read current file: {error}"))?;
    bytes
        .map(|bytes| {
            String::from_utf8(bytes)
                .map(Arc::from)
                .map_err(|error| error.to_string())
        })
        .transpose()
}

fn current_file(root: &Path, path: &Path) -> io::Result<Option<Vec<u8>>> {
    let resolved = tempest_project::resolve_path(path)?;
    if resolved != path || !resolved.starts_with(root) {
        return Err(io::Error::other("This path is not a project file."));
    }
    match tempest_project::read_bounded(&resolved, 8 * 1024 * 1024) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        result => result.map(Some),
    }
}

fn history_row(
    id: DocumentId,
    index: usize,
    address: Address,
    tab: &HistoryTab,
    ui: &HistoryUi,
    now: u64,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    let a = cx.global::<ThemeAdapter>();
    let s = &a.scales;
    let c = &a.theme.color;
    let row = &tab.rows[address.row];
    let revision = address.revision(&tab.rows);
    let file = address.file(&tab.rows);
    let (at_ms, kind, label) = match row {
        Row::Group { at_ms, .. } if address.child.is_none() => {
            (Some(*at_ms), None, row.group_summary())
        }
        Row::Group { .. } => {
            let file = file.unwrap();
            (
                None,
                file.deleted.then(|| "Deleted".to_owned()),
                Some(file.path.to_string_lossy().into_owned()),
            )
        }
        Row::Label { at_ms, text, .. } => (
            Some(*at_ms),
            Some(row.kind_label().into()),
            Some(text.clone()),
        ),
        _ => {
            let revision = revision.unwrap();
            let kind = match (row, address.child) {
                (Row::Saves { count, .. }, None) => format!("{count} saves"),
                (Row::Saves { .. }, Some(_)) => "Save".into(),
                _ => row.kind_label().into(),
            };
            (
                Some(revision.revision.saved_at_ms),
                Some(kind),
                revision.label.clone(),
            )
        }
    };
    let selectable = address.selectable(&tab.rows);
    let expanded = ui.expanded.contains(&address.row);
    let selected = tab.selected == Some(address.row)
        && (address.child == ui.child || (!expanded && address.child.is_none()));
    let disclosure = row.child_count() > 0 && address.child.is_none();
    let chevron = length(s.metric.tree_chevron_box);
    div()
        .id(("history-row", index))
        .debug_selector(move || format!("history-row-{index}"))
        .flex()
        .items_center()
        .h(length(s.metric.tree_row_height))
        .w_full()
        .pr(length(s.metric.dock_tab_padding_x))
        .pl(length(
            s.metric.dock_tab_padding_x
                + if address.child.is_some() {
                    s.metric.tree_indent
                } else {
                    0.
                },
        ))
        .gap(length(s.space.step_1))
        .when(selected, |el| el.bg(color(c.fill_selected)))
        .when(!selected && selectable, |el| {
            el.hover(|el| el.bg(color(c.fill_hover)))
        })
        .child(
            div()
                .id(("history-disclosure", index))
                .w(chevron)
                .flex_shrink_0()
                .when(disclosure, |el| {
                    el.debug_selector(move || format!("history-disclosure-{index}"))
                        .flex()
                        .items_center()
                        .justify_center()
                        .h_full()
                        .cursor_pointer()
                        .child(
                            svg()
                                .path(if expanded {
                                    "icons/chevron-down.svg"
                                } else {
                                    "icons/chevron-right.svg"
                                })
                                .size(length(s.metric.icon_sm))
                                .text_color(color(c.text_secondary)),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.focus_editor(window, cx);
                            this.toggle_history_group(id, address.row, cx);
                            cx.stop_propagation();
                        }))
                }),
        )
        .when_some(at_ms, |el, at_ms| {
            el.child(
                div()
                    .flex_shrink_0()
                    .text_color(color(c.text_secondary))
                    .child(time_label(at_ms, now)),
            )
        })
        .when_some(kind, |el, kind| el.child(div().flex_shrink_0().child(kind)))
        .when_some(label, |el, label| {
            el.child(
                div()
                    .flex_1()
                    .min_w(length(s.space.step_0))
                    .truncate()
                    .text_color(color(c.text_secondary))
                    .child(label),
            )
        })
        .when(selectable, |el| {
            el.cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus_editor(window, cx);
                    this.pick_local_history_row(id, address, cx);
                }))
        })
}

impl Foundation {
    fn local_history_target(&self) -> Option<Scope> {
        if let Some(target) = &self.menu_target {
            return self.history_tree_target(target);
        }
        self.local_history_relative(self.documents.active()?.key()?.path())
            .map(Scope::File)
    }

    fn local_history_selection(&self) -> Option<Scope> {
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
        let start = buffer.byte_to_line(range.start) as u32;
        let end = buffer.byte_to_line(range.end - 1) as u32 + 1;
        Some(Scope::Selection {
            path: self.local_history_relative(doc.key()?.path())?,
            lines: start..end,
        })
    }

    pub(crate) fn history_tree_target(
        &self,
        target: &crate::tree::ContextMenuRequest,
    ) -> Option<Scope> {
        if target.folder {
            self.history_relative(&target.path)
                .filter(|path| path.as_os_str().is_empty() || file_relative(path))
                .map(|path| Scope::Folder(path.to_owned()))
        } else {
            self.local_history_relative(&target.path).map(Scope::File)
        }
    }

    pub(crate) fn local_history_relative(&self, path: &Path) -> Option<PathBuf> {
        let relative = self.history_relative(path)?;
        file_relative(relative).then(|| relative.to_owned())
    }

    fn history_relative<'a>(&self, path: &'a Path) -> Option<&'a Path> {
        let root = self.canonical_file_operation_root.as_deref()?;
        if self.history_recorder()?.history().root() != root {
            return None;
        }
        path.strip_prefix(root)
            .ok()
            .or_else(|| path.strip_prefix(self.project_root.as_deref()?).ok())
    }

    pub(crate) fn local_history_action_context(&self, context: &mut ActionContext) {
        context.history_target = self.local_history_target().is_some();
        context.history_revision = self
            .documents
            .active
            .is_some_and(|id| self.can_revert_history(id));
        context.history_list_focused = self.editor_focused()
            && self
                .documents
                .active()
                .and_then(|doc| doc.local_history())
                .is_some_and(|tab| tab.status == Status::Ready);
        context.history_selection = self.local_history_selection().is_some();
        context.history_ready = self.history_recorder().is_some();
        context.history_view = self
            .documents
            .active()
            .is_some_and(|doc| doc.local_history().is_some());
    }

    fn history_source(&self, path: &Path) -> HistorySource {
        HistorySource {
            open: self
                .history_open_file(path)
                .map(|doc| (doc.id, doc.version)),
            saved: self.documents.successful_save_revision(),
            worktree: self.git.marker_epoch,
            workspace: self.workspace_history.revision(),
        }
    }

    fn history_dirty_buffer(&self, source: HistorySource) -> Option<Buffer> {
        let doc = self.documents.get(source.open?.0)?;
        doc.dirty
            .then_some(doc.buffer.as_ref()?)
            .map(Buffer::snapshot)
    }

    fn history_open_file(&self, path: &Path) -> Option<&crate::state::documents::Document> {
        self.documents
            .tabs
            .iter()
            .find(|doc| doc.view.is_none() && doc.matches_file_path(path))
    }

    fn history_write_available(&self, ui: &HistoryUi) -> bool {
        !self.file_operation && ui.operation.is_none()
    }

    pub(crate) fn can_restore_history(&self, id: DocumentId) -> bool {
        self.diff_ui(id).is_some_and(|ui| {
            self.history_write_available(&ui.history)
                && ui
                    .history
                    .comparison
                    .as_ref()
                    .is_some_and(|text| text.missing && text.after.is_none())
        }) && self
            .documents
            .get(id)
            .and_then(|doc| doc.local_history())
            .is_some_and(|tab| tab.status == Status::Ready && matches!(tab.scope, Scope::Folder(_)))
    }

    fn can_revert_history(&self, id: DocumentId) -> bool {
        let Some(tab) = self.documents.get(id).and_then(|doc| doc.local_history()) else {
            return false;
        };
        tab.status == Status::Ready
            && self.diff_ui(id).is_some_and(|ui| {
                self.history_write_available(&ui.history)
                    && ui.history.comparison.as_ref().is_some_and(|text| {
                        !text.missing
                            && text
                                .after
                                .as_ref()
                                .is_none_or(|after| *after == text.current)
                            && if matches!(tab.scope, Scope::Selection { .. }) {
                                tab.diff.content.as_ref().is_some_and(|content| {
                                    content.as_ref().is_ok_and(|rows| {
                                        !rows.layout(tab.diff.mode).changes.is_empty()
                                    })
                                })
                            } else {
                                text.revision != text.current
                            }
                    })
            })
            && self.documents.history_target_is_writable(id)
    }

    fn revert_folder_history(
        &mut self,
        id: DocumentId,
        stamp: u64,
        restore: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self
            .documents
            .active()
            .filter(|doc| doc.id == id)
            .and_then(|doc| doc.local_history())
        else {
            return;
        };
        let ui = &self.diff.tabs[&id].history;
        if tab.status != Status::Ready
            || !matches!(tab.scope, Scope::Folder(_))
            || ui.stamp != stamp
            || !self.history_write_available(ui)
        {
            return;
        }
        let Some(address) = ui.selection(tab) else {
            return;
        };
        let store = ui.store.as_ref().unwrap().clone();
        let sources = Sources::capture(&self.documents, |_| None);
        let load_group = |files: &[FolderFile]| {
            files
                .iter()
                .map(|file| {
                    let path = store.root().join(&file.path);
                    let revision = file
                        .revision
                        .clone()
                        .ok_or_else(|| format!("No stored content for {}.", file.path.display()))?;
                    let doc = self.history_open_file(&path);
                    let source = doc.map(|doc| (doc.id, doc.version));
                    let buffer = doc
                        .filter(|doc| doc.dirty)
                        .and_then(|doc| doc.buffer.as_ref())
                        .map(Buffer::snapshot);
                    Ok((path, revision, file.after.clone(), source, buffer))
                })
                .collect::<Result<Vec<_>, String>>()
        };
        let failure_title = if restore {
            "Could not restore file"
        } else {
            "Could not revert group"
        };
        let (at_ms, target, group) = if restore {
            let Some(revision) = address.revision(&tab.rows) else {
                return;
            };
            let Some(text) = ui.comparison.clone().filter(|text| text.missing) else {
                return;
            };
            let request = ui.request.as_ref().unwrap();
            (
                revision.revision.saved_at_ms,
                Some(RevertTarget {
                    path: request.path.clone(),
                    source: request.source.open,
                    text,
                    block: None,
                }),
                Vec::new(),
            )
        } else {
            let Row::Group {
                at_ms, kind, files, ..
            } = &tab.rows[address.row]
            else {
                return;
            };
            if address.child.is_some() || files.is_empty() || *kind == EventKind::Label {
                return;
            }
            match load_group(files) {
                Ok(group) => (*at_ms, None, group),
                Err(error) => {
                    self.replace_dialog(Some(Dialog::notice(failure_title.into(), error)));
                    cx.notify();
                    return;
                }
            }
        };
        let label = format!("Revert to {}", time_label(at_ms, now_ms()));
        let root = store.root().to_owned();
        let work_root = root.clone();
        let work = cx.background_executor().spawn(async move {
            let targets = if let Some(target) = target {
                vec![target]
            } else {
                let mut targets = Vec::new();
                for (path, revision, after, source, buffer) in group {
                    let text = compared_text(&store, &path, &revision, buffer)
                        .map_err(|error| format!("{}: {error}", revision.path.display()))?;
                    if let Some(after) = after
                        && (text.missing || text.current != revision_text(&store, &after)?)
                    {
                        return Err(disk_changed(&revision.path));
                    }
                    if text.missing || text.current != text.revision {
                        targets.push(RevertTarget {
                            path,
                            source,
                            text,
                            block: None,
                        });
                    }
                }
                targets
            };
            build_revert_plan(&work_root, &sources, &targets)
        });
        self.diff.tabs.get_mut(&id).unwrap().history.operation =
            Some(cx.spawn(async move |this, cx| {
                let result = work.await;
                let _ = this.update(cx, |this, cx| {
                    let Some(ui) = this.diff.tabs.get_mut(&id) else {
                        return;
                    };
                    ui.history.operation = None;
                    if this.canonical_file_operation_root.as_deref() != Some(root.as_path()) {
                        return;
                    }
                    let result = if this.file_operation {
                        Err("Another file operation is in progress.".into())
                    } else {
                        result
                    };
                    match result {
                        Ok(plan) if !plan.files.is_empty() || !plan.ops.is_empty() => {
                            this.apply_revert_and_refresh(id, plan, label, cx);
                        }
                        Ok(_) => {}
                        Err(error) => {
                            this.replace_dialog(Some(Dialog::notice(failure_title.into(), error)));
                            if restore && this.documents.active == Some(id) {
                                this.diff.tabs.get_mut(&id).unwrap().history.request = None;
                                this.sync_local_history_diff(id, cx);
                            }
                        }
                    }
                    cx.notify();
                });
            }));
        cx.notify();
    }

    pub(crate) fn revert_history_revision(
        &mut self,
        id: DocumentId,
        stamp: u64,
        change: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        if self.documents.active != Some(id) || !self.can_revert_history(id) {
            return;
        }
        let tab = self.documents.get(id).unwrap().local_history().unwrap();
        let ui = &self.diff.tabs[&id].history;
        if ui.stamp != stamp {
            return;
        }
        let revision = ui
            .selection(tab)
            .and_then(|address| address.revision(&tab.rows))
            .unwrap();
        let rows = tab
            .diff
            .content
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap()
            .layout(tab.diff.mode);
        let mut block = change.map(|change| change_block(rows, change));
        if let Some(tracked) = &ui.selection_history {
            let scope = tracked.block(revision.revision.id);
            block = Some(match block {
                Some(block) => Block {
                    left: (scope.left.start + block.left.start)
                        ..(scope.left.start + block.left.end),
                    right: (scope.right.start + block.right.start)
                        ..(scope.right.start + block.right.end),
                },
                None => scope,
            });
        }
        let target = RevertTarget {
            path: tab.diff.path.clone(),
            source: ui.request.as_ref().unwrap().source.open,
            text: ui.comparison.clone().unwrap(),
            block,
        };
        let label = format!(
            "Revert to {}",
            time_label(revision.revision.saved_at_ms, now_ms())
        );
        let root = ui.store.as_ref().unwrap().root().to_owned();
        let open_source = self
            .history_open_file(&target.path)
            .map(|doc| (doc.id, doc.version));
        if open_source != target.source {
            let relative = target.path.strip_prefix(&root).unwrap_or(&target.path);
            self.refuse_history_revert(id, PlanError::Stale(relative.to_owned()).to_string(), cx);
            return;
        }
        let sources = Sources::capture(&self.documents, |_| None);
        let work_root = root.clone();
        let work = cx
            .background_executor()
            .spawn(async move { build_revert_plan(&work_root, &sources, &[target]) });
        self.diff.tabs.get_mut(&id).unwrap().history.operation =
            Some(cx.spawn(async move |this, cx| {
                let result = work.await;
                let _ = this.update(cx, |this, cx| {
                    let Some(ui) = this.diff.tabs.get_mut(&id) else {
                        return;
                    };
                    ui.history.operation = None;
                    if this.documents.active != Some(id)
                        || ui.history.stamp != stamp
                        || this.canonical_file_operation_root.as_deref() != Some(root.as_path())
                    {
                        cx.notify();
                        return;
                    }
                    match result {
                        Ok(plan) => this.apply_revert_and_refresh(id, plan, label, cx),
                        Err(error) => this.refuse_history_revert(id, error, cx),
                    }
                    cx.notify();
                });
            }));
        cx.notify();
    }

    fn refuse_history_revert(&mut self, id: DocumentId, error: String, cx: &mut Context<Self>) {
        self.replace_dialog(Some(Dialog::notice(
            "Could not revert revision".into(),
            error,
        )));
        self.diff.tabs.get_mut(&id).unwrap().history.request = None;
        self.sync_local_history_diff(id, cx);
    }

    #[cfg(test)]
    pub(crate) fn revert_plan(&self, targets: &[RevertTarget]) -> Result<EditPlan, String> {
        let root = self
            .canonical_file_operation_root
            .as_deref()
            .ok_or("Open a project to revert a revision.")?;
        let sources = Sources::capture(&self.documents, |_| None);
        build_revert_plan(root, &sources, targets)
    }

    fn apply_revert_and_refresh(
        &mut self,
        id: DocumentId,
        plan: EditPlan,
        label: String,
        cx: &mut Context<Self>,
    ) {
        self.apply_revert(plan, label, cx);
        if self.refactor.applying
            && let Some(recorder) = self.history_recorder()
        {
            let (finished, wait) = oneshot::channel();
            recorder.run(move |_, _| {
                let _ = finished.send(());
            });
            cx.spawn(async move |this, cx| {
                if wait.await.is_ok() {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(ui) = this.diff.tabs.get_mut(&id) {
                            ui.history.activation = 0;
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
    }

    pub(crate) fn apply_revert(
        &mut self,
        mut plan: EditPlan,
        label: String,
        cx: &mut Context<Self>,
    ) {
        plan.label.clone_from(&label);
        let mut origin = Origin::new(label);
        origin.history = HistoryMark::Revert;
        self.apply_refactor(plan, origin, false, cx);
    }
}

fn build_revert_plan(
    root: &Path,
    sources: &Sources,
    targets: &[RevertTarget],
) -> Result<EditPlan, String> {
    let mut plan =
        EditPlan::empty("Revert", EditSource::Inline, root).map_err(|error| error.to_string())?;
    let mut paths = HashSet::new();
    let mut restores = Vec::new();
    for target in targets {
        let path = &target.path;
        let relative = path
            .strip_prefix(root)
            .map_err(|_| "This path is outside the project.")?;
        if !paths.insert(path) {
            return Err(format!(
                "More than one revert targets {}.",
                relative.display()
            ));
        }
        if target.text.missing {
            if target.source.is_some() {
                return Err(format!("{} is open in the editor.", relative.display()));
            }
            restores.push(target);
            continue;
        }
        let source = target.source;
        let key =
            DocumentKey::new(path).map_err(|error| format!("{}: {error}", relative.display()))?;
        if key.path() != path {
            return Err(format!(
                "{} is no longer the same project path.",
                relative.display()
            ));
        }
        let mut edit = resolve_bytes(
            &key,
            source.map(|(_, version)| version),
            vec![target.change()],
            sources,
            root,
        )
        .map_err(|error| match error {
            PlanError::Stale(_) => PlanError::Stale(relative.to_owned()).to_string(),
            PlanError::InvalidRange(_) if source.is_none() => disk_changed(relative),
            _ => format!("Could not resolve changes to {}.", relative.display()),
        })?;
        if let Some(conflict) = edit.conflicts.first() {
            return Err(format!("{}: {}", relative.display(), conflict.reason));
        }
        let Some(mut file) = edit.files.pop() else {
            // The displayed change can become a no-op when the disk already has the revision.
            return Err(disk_changed(relative));
        };
        let resolved_source = match file.target {
            Target::Open { id, version } => Some((id, version)),
            Target::Disk { .. } | Target::Created => None,
        };
        if resolved_source != source {
            return Err(PlanError::Stale(relative.to_owned()).to_string());
        }
        if file.before.serialize() != target.text.current.as_ref() {
            return Err(disk_changed(relative));
        }
        if target.block.is_none() {
            if source.is_some()
                && Buffer::new(&target.text.revision).serialize() != *target.text.revision
            {
                return Err(format!(
                    "The editor cannot preserve the stored line endings in {}.",
                    relative.display()
                ));
            }
            file.history_revision = Some(target.text.revision.clone());
        }
        plan.files.push(file);
    }
    for target in restores {
        let path = &target.path;
        let relative = path.strip_prefix(root).unwrap();
        plan.push_restore(path.clone(), Arc::from(target.text.revision.as_bytes()))
            .map_err(|conflict| format!("{}: {}", relative.display(), conflict.reason))?;
    }
    plan.keep_open_edits_unsaved();
    Ok(plan)
}

impl RevertTarget {
    fn change(&self) -> Change {
        let current = normalize_crlf(self.text.current.as_bytes());
        let revision = normalize_crlf(self.text.revision.as_bytes());
        let (right, left) = match &self.block {
            Some(block) => (
                line_bytes(&current, &block.right),
                line_bytes(&revision, &block.left),
            ),
            None => (0..current.len(), 0..revision.len()),
        };
        let replacement = std::str::from_utf8(&revision[left]).expect("revision is UTF-8");
        if self.block.is_some() && !replacement.is_empty() {
            // A scoped slice can put a former last line next to untouched lines.
            if right.end < current.len() && !replacement.ends_with('\n') {
                return Change::new(right, format!("{replacement}\n"));
            }
            if right.start == current.len() && current.last().is_some_and(|&b| b != b'\n') {
                return Change::new(right, format!("\n{replacement}"));
            }
        }
        Change::new(right, replacement)
    }
}

fn line_bytes(text: &[u8], lines: &Range<u32>) -> Range<usize> {
    let offset = |line| {
        if line == 0 {
            0
        } else {
            text.iter()
                .enumerate()
                .filter(|&(_, byte)| *byte == b'\n')
                .nth(line as usize - 1)
                .map_or(text.len(), |(index, _)| index + 1)
        }
    };
    offset(lines.start)..offset(lines.end)
}

fn disk_changed(path: &Path) -> String {
    format!(
        "{} changed on disk after the diff was built.",
        path.display()
    )
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn history_change_controls(
    id: DocumentId,
    stamp: u64,
    cx: &Context<Foundation>,
) -> super::RowControl {
    let owner = cx.entity().downgrade();
    Box::new(move |index, cx| {
        let entity = owner.upgrade()?;
        let owner = owner.clone();
        let a = cx.global::<ThemeAdapter>();
        let s = &a.scales;
        let c = &a.theme.color;
        let selector = format!("history-revert-change-{index}");
        let button = div()
            .id(("history-revert-change", index))
            .debug_selector({
                let selector = selector.clone();
                move || selector.clone()
            })
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .rounded(length(s.radius.sm))
            .bg(color(c.surface_chrome))
            .hover(|el| el.bg(color(c.fill_hover)))
            .cursor_pointer()
            .child(
                svg()
                    .path("icons/chevron-right.svg")
                    .size(length(s.metric.icon_sm))
                    .text_color(color(c.text_primary)),
            )
            .on_click(move |_, _, cx| {
                let _ = owner.update(cx, |this, cx| {
                    this.revert_history_revision(id, stamp, Some(index), cx);
                });
                cx.stop_propagation();
            });
        Some(
            div()
                .absolute()
                .right(length(s.metric.scrollbar_width))
                .top(length(s.space.step_0))
                .h_full()
                .w(length(s.metric.toolbar_button_width))
                .child(entity.read(cx).tooltips.anchor(
                    &selector,
                    Content::Text("Revert this change".into()),
                    button,
                    a,
                ))
                .into_any_element(),
        )
    })
}

pub(crate) fn register(
    el: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    el.when(ActionId::ShowHistory.spec().enabled(context, true), |el| {
        el.on_action(cx.listener(|this, _: &actions::ShowHistory, window, cx| {
            let target = this.local_history_target();
            this.clear_menu(cx);
            if let Some(scope) = target
                && this.open_local_history_tab(scope, None, cx).is_some()
            {
                this.focus_editor(window, cx);
            }
        }))
    })
    .when(
        ActionId::ShowHistoryForSelection
            .spec()
            .enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::ShowHistoryForSelection, window, cx| {
                    let target = this.local_history_selection();
                    this.clear_menu(cx);
                    if let Some(scope) = target
                        && this.open_local_history_tab(scope, None, cx).is_some()
                    {
                        this.focus_editor(window, cx);
                    }
                }),
            )
        },
    )
    .when(
        ActionId::RevertToRevision.spec().enabled(context, true),
        |el| {
            el.on_action(cx.listener(|this, _: &actions::RevertToRevision, _, cx| {
                let Some(id) = this.documents.active else {
                    return;
                };
                if let Some(ui) = this.diff_ui(id) {
                    this.revert_history_revision(id, ui.history.stamp, None, cx);
                }
            }))
        },
    )
    .when(
        context.history_list_focused && !context.dialog_open && !context.popup_open,
        |el| {
            el.on_action(cx.listener(|this, _: &actions::MoveUp, _, cx| {
                this.move_local_history_selection(false, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::MoveDown, _, cx| {
                this.move_local_history_selection(true, cx);
            }))
        },
    )
    .when(ActionId::PutLabel.spec().enabled(context, true), |el| {
        el.on_action(cx.listener(|this, _: &actions::PutLabel, window, cx| {
            this.open_put_label(window, cx);
        }))
    })
    .map(|el| crate::recent_changes::register(el, context, cx))
    .when(
        ActionId::FilterHistory.spec().enabled(context, true),
        |el| {
            el.on_action(cx.listener(|this, _: &actions::FilterHistory, window, cx| {
                if let Some(id) = this.documents.active {
                    this.open_history_filter(id, window, cx);
                }
            }))
        },
    )
}

const FILTER_PLACEHOLDER: &str = "Filter revisions";

impl Foundation {
    pub(crate) fn open_history_filter(
        &mut self,
        id: DocumentId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self
            .documents
            .active()
            .filter(|doc| doc.id == id)
            .and_then(|doc| doc.local_history())
        else {
            return;
        };
        if self.history_filter_focused(id) {
            return;
        }
        let buffer = Buffer::new(&tab.filter);
        self.open_owned_popup(Owned::HistoryFilter(id), Popup::input_only(), window, cx);
        self.line_input = Some(LineInput {
            selections: SelectionSet::caret(buffer.len_bytes()),
            buffer,
            ..LineInput::default()
        });
    }

    fn history_filter_focused(&self, id: DocumentId) -> bool {
        self.owned_popup() == Some(&Owned::HistoryFilter(id))
            && self.documents.active == Some(id)
            && self.focus.owns(FocusRegion::Query)
    }

    pub(crate) fn sync_history_filter_input(&mut self, id: DocumentId, cx: &mut Context<Self>) {
        let focused = self.history_filter_focused(id);
        let Some(input) = &self.line_input else {
            return;
        };
        let mut committed = input.buffer.serialize();
        let preview = (focused && input.composition().is_some()).then(|| input.text());
        // The shared focus change can commit a mark before the popup sees the blur.
        let committed_on_blur = !focused
            && self
                .diff_ui(id)
                .is_some_and(|ui| ui.history.filter.preview.as_ref() == Some(&committed));
        if let Some(tab) = self
            .documents
            .get_mut(id)
            .and_then(|doc| doc.local_history_mut())
        {
            if committed_on_blur {
                committed.clone_from(&tab.filter);
            } else {
                tab.filter.clone_from(&committed);
            }
        }
        let query = preview.clone().unwrap_or(committed);
        if let Some(ui) = self.diff.tabs.get_mut(&id) {
            ui.history.filter.preview = preview;
        }
        if !focused {
            self.popup_generation += 1;
            self.popup = None;
            self.diff.owned_popup = None;
            self.close_line_input(cx);
            if self.focus.owns(FocusRegion::Query) {
                self.focus.set(FocusRegion::Editor);
            }
            cx.notify();
        }
        self.sync_history_filter(id, query, cx);
    }

    pub(crate) fn history_filter_key(
        &mut self,
        id: DocumentId,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match key {
            "up" | "down" => self.step_local_history_selection(key == "down", cx),
            "escape"
                if self
                    .line_input
                    .as_ref()
                    .is_some_and(|input| !input.buffer.is_empty()) =>
            {
                let now = self.input_now();
                let input = self.line_input.as_mut().unwrap();
                input.selections.selections[0] = Selection {
                    anchor: 0,
                    head: input.buffer.len_bytes(),
                };
                input.edit(EditCommand::Insert(""), EditKind::Isolated, now);
                self.sync_history_filter_input(id, cx);
                self.reset_caret(cx);
                window.notify_text_input_changed(&self.focus_handle);
            }
            "enter" | "escape" => {
                self.sync_history_filter_input(id, cx);
                self.close_popup(window, cx);
            }
            _ => return false,
        }
        true
    }

    fn sync_history_filter(&mut self, id: DocumentId, query: String, cx: &mut Context<Self>) {
        let Some(tab) = self.documents.get(id).and_then(|doc| doc.local_history()) else {
            return;
        };
        if matches!(tab.status, Status::Loading | Status::Failed(_)) {
            return;
        }
        let Some(ui) = self.diff.tabs.get_mut(&id).map(|ui| &mut ui.history) else {
            return;
        };
        let (Some(store), Some(rows)) = (ui.store.clone(), ui.filter.source.clone()) else {
            return;
        };
        let filter = &mut ui.filter;
        if filter.query == query {
            return;
        }
        filter.query.clone_from(&query);
        filter.cancel();
        let stamp = filter.stamp;
        let cancelled = Arc::new(AtomicBool::new(false));
        let executor = cx.background_executor().clone();
        let work = executor.clone().spawn({
            let cancelled = cancelled.clone();
            async move {
                debug_assert!(!executor.is_main_thread());
                if query.is_empty() {
                    Some(rows.to_vec())
                } else {
                    search_history_content(&store, &rows, &query, &cancelled)
                }
            }
        });
        let task = cx.spawn(async move |this, cx| {
            if let Some(rows) = work.await {
                let _ = this.update(cx, |this, cx| {
                    this.finish_history_filter(id, stamp, rows, cx)
                });
            }
        });
        filter.task = Some((task, CancelOnDrop(cancelled)));
    }

    pub(crate) fn finish_history_filter(
        &mut self,
        id: DocumentId,
        stamp: u64,
        rows: Vec<Row>,
        cx: &mut Context<Self>,
    ) {
        let Some(ui) = self.diff.tabs.get_mut(&id).map(|ui| &mut ui.history) else {
            return;
        };
        if ui.filter.stamp != stamp {
            return;
        }
        ui.filter.task = None;
        let Some(tab) = self
            .documents
            .get_mut(id)
            .and_then(|doc| doc.local_history_mut())
        else {
            return;
        };
        let preferred = ui.preferred_selection(tab);
        ui.set_rows(tab, rows, preferred.as_ref());
        if !ui.filter.query.is_empty() && tab.rows.is_empty() {
            tab.status = Status::NoMatches;
        }
        self.sync_local_history_diff(id, cx);
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn history_filter_request_for_test(
        &self,
        id: DocumentId,
    ) -> Option<(u64, Arc<AtomicBool>)> {
        let filter = &self.diff_ui(id)?.history.filter;
        let (_, cancelled) = filter.task.as_ref()?;
        Some((filter.stamp, cancelled.0.clone()))
    }

    fn render_history_filter(
        &self,
        id: DocumentId,
        query: &str,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let s = &a.scales;
        let c = &a.theme.color;
        let focused = self.history_filter_focused(id);
        let placeholder = query.is_empty();
        div()
            .id("history-filter-input")
            .debug_selector(|| "history-filter-input".into())
            .relative()
            .mx(length(s.space.step_2))
            .my(length(s.space.step_1))
            .h(length(s.metric.picker_input_height))
            .flex_shrink_0()
            .flex()
            .items_center()
            .overflow_hidden()
            .rounded(length(s.radius.sm))
            .bg(color(c.surface_raised))
            .border(length(s.border.hairline))
            .border_color(color(if focused {
                c.focus_ring
            } else {
                c.border_default
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    if this.history_filter_focused(id) {
                        this.query_pointer(
                            event.position,
                            event.modifiers.shift,
                            event.click_count,
                            window,
                            cx,
                        );
                        if let Some(popup) = &mut this.popup {
                            popup.query_dragging = true;
                        }
                    } else {
                        this.open_history_filter(id, window, cx);
                    }
                }),
            )
            .when_else(
                focused,
                |el| el.child(self.owned_popup_query(FILTER_PLACEHOLDER, true, cx)),
                |el| {
                    el.child(
                        div()
                            .px(length(s.metric.picker_input_padding_x))
                            .truncate()
                            .text_color(color(if placeholder {
                                c.text_secondary
                            } else {
                                c.text_primary
                            }))
                            .child(if placeholder {
                                FILTER_PLACEHOLDER.to_owned()
                            } else {
                                query.to_owned()
                            }),
                    )
                },
            )
    }
}

fn search_history_content(
    store: &ProjectHistory,
    rows: &[Row],
    query: &str,
    cancelled: &AtomicBool,
) -> Option<Vec<Row>> {
    let query = fold_content(query);
    let mut blobs = HashMap::new();
    let mut filtered = Vec::new();
    for row in rows {
        if cancelled.load(Ordering::Relaxed) {
            return None;
        }
        if let Some(row) = row.matching_content(|revision| {
            if cancelled.load(Ordering::Relaxed) {
                return false;
            }
            *blobs.entry(revision.object.clone()).or_insert_with(|| {
                match revision_text(store, revision) {
                    Ok(text) => fold_content(&text).contains(&query),
                    Err(error) => {
                        log::warn!("Could not search local history: {error}");
                        false
                    }
                }
            })
        }) {
            filtered.push(row);
        }
    }
    (!cancelled.load(Ordering::Relaxed)).then_some(filtered)
}

impl Foundation {
    pub(crate) fn open_perf_history(&mut self, mut tab: HistoryTab, cx: &mut Context<Self>) {
        tab.selected = Some(0);
        tab.status = Status::Ready;
        let id = self
            .documents
            .open_view(tab.diff.path.clone(), GitView::History(tab));
        self.diff.tabs.entry(id).or_default().perf = true;
        self.ensure_active_tab_visible();
        cx.notify();
    }
}
