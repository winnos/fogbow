//! Centre pickers share the platform text-input target and the Squall list shell.
use crate::{
    foundation::Foundation,
    owned_popup::Owned,
    state::{
        actions::ActionId,
        focus::FocusRegion,
        popup::{Effect, Files, Item, LineColumn, ListState, Mode, Popup},
    },
    theme_adapter::{ThemeAdapter, color, length, no_fill, shadow},
};
use gpui::{prelude::*, *};
use gpui_component::scroll::{Scrollbar, ScrollbarMode};
use std::{
    cell::Cell,
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[cfg(test)]
thread_local! { pub(crate) static STATE_ROW: std::cell::RefCell<Option<TextLayout>> = const { std::cell::RefCell::new(None) }; }
// The state row is one text element; tests read back the text it laid out.
pub(crate) fn state_text(text: impl Into<SharedString>) -> StyledText {
    let text = StyledText::new(text);
    #[cfg(test)]
    STATE_ROW.with(|row| *row.borrow_mut() = Some(text.layout().clone()));
    text
}

// Walks outlive picker sessions. Key by owner and root so closing a picker or
// switching projects cannot start a duplicate refresh of the same root.
#[derive(Default)]
struct IndexWalks(HashSet<(EntityId, PathBuf)>);
impl Global for IndexWalks {}

pub(crate) struct Session {
    pub state: Popup,
    pub actions: Vec<ActionId>,
    pub files: Option<FileSession>,
    pub tabs: Option<TabSession>,
    pub symbols: Option<crate::state::symbols::SymbolSession>,
    pub typescript: Option<Vec<crate::state::typescript::Row>>,
    pub branches: Option<crate::state::vcs::BranchSession>,
    pub(crate) scroll: UniformListScrollHandle,
    pub(crate) query_scroll: Cell<f32>,
    pub query_dragging: bool,
    pub usages: Option<crate::usages_popup::Session>,
    pub everywhere: Option<crate::search_everywhere::Session>,
    pub test_subject_paths: Vec<PathBuf>,
}
impl Session {
    pub(crate) fn empty(max: usize) -> Self {
        Self {
            state: Popup::new(Vec::new(), max),
            actions: Vec::new(),
            files: None,
            tabs: None,
            symbols: None,
            typescript: None,
            branches: None,
            scroll: UniformListScrollHandle::new(),
            query_scroll: Cell::default(),
            query_dragging: false,
            usages: None,
            everywhere: None,
            test_subject_paths: Vec::new(),
        }
    }
}

pub(crate) struct TabSession {
    pub ids: Vec<crate::state::documents::DocumentId>,
    control_held: bool,
}
pub(crate) struct FileSession {
    pub recent: bool,
    pub root: PathBuf,
    pub index: Option<Arc<Files>>,
    pub shown_index: Option<Arc<Files>>,
    requested_query: Option<String>,
    pub request: u64,
    pub work_cancelled: Arc<AtomicBool>,
}
impl Drop for FileSession {
    fn drop(&mut self) {
        self.work_cancelled.store(true, Ordering::Relaxed);
    }
}

impl Foundation {
    pub(crate) fn open_test_subject_popup(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = paths
            .iter()
            .map(|path| Item {
                text: self.picker_path_label(path),
                enabled: true,
            })
            .collect();
        let max_rows = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        self.cancel_tree_edit(cx);
        self.begin_popup(false, window, cx);
        self.close_signature();
        self.close_completion();
        self.popup = Some(Session {
            state: Popup::list_only(items, max_rows),
            actions: Vec::new(),
            files: None,
            tabs: None,
            symbols: None,
            typescript: None,
            branches: None,
            scroll: UniformListScrollHandle::new(),
            query_scroll: Cell::default(),
            query_dragging: false,
            usages: None,
            everywhere: None,
            test_subject_paths: paths,
        });
        cx.notify();
    }
}

impl Foundation {
    pub(crate) fn begin_typescript_popup(
        &mut self,
        max: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.popup.is_some() {
            self.close_popup(window, cx);
        }
        self.begin_popup(false, window, cx);
        let mut state = Popup::indexing(max);
        state.mode = Mode::ListOnly;
        self.popup = Some(Session {
            state,
            actions: Vec::new(),
            files: None,
            tabs: None,
            symbols: None,
            typescript: Some(Vec::new()),
            branches: None,
            scroll: UniformListScrollHandle::new(),
            query_scroll: Cell::default(),
            query_dragging: false,
            usages: None,
            everywhere: None,
            test_subject_paths: Vec::new(),
        });
        cx.notify();
    }

    pub(crate) fn open_target_list(
        &mut self,
        mut symbols: crate::state::symbols::SymbolSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.definition_current(&symbols.origin) {
            return;
        }
        if self.popup.is_some() {
            self.close_popup(window, cx);
        }
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        let state = Popup::new(
            symbols
                .rows
                .iter()
                .map(|row| Item {
                    text: row.name.clone(),
                    enabled: true,
                })
                .collect(),
            max,
        );
        self.begin_popup(true, window, cx);
        self.close_signature();
        symbols.ticket = Some(
            symbols
                .slot
                .begin(&self.symbol_target_current(&symbols.origin)),
        );
        self.popup = Some(Session {
            state,
            actions: Vec::new(),
            files: None,
            tabs: None,
            symbols: Some(symbols),
            typescript: None,
            branches: None,
            scroll: UniformListScrollHandle::new(),
            query_scroll: Cell::default(),
            query_dragging: false,
            usages: None,
            everywhere: None,
            test_subject_paths: Vec::new(),
        });
        cx.notify();
    }
    pub(crate) fn symbol_target_current(
        &self,
        origin: &crate::state::navigation::Request,
    ) -> crate::state::requests::Current {
        let doc = self.documents.active();
        crate::state::requests::Current {
            session: self.lsp_epoch,
            generation: self.definition_generation(origin),
            document: doc.map(|d| d.id),
            version: doc.map_or(0, |d| d.version),
            anchor: doc.map_or(crate::state::requests::Anchor::None, |d| {
                crate::state::requests::Anchor::Selections(d.selections.clone())
            }),
        }
    }
    pub(crate) fn begin_symbol_popup(
        &mut self,
        kind: crate::state::symbols::SymbolList,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.popup.is_some() {
            self.close_popup(window, cx);
        }
        self.begin_popup(true, window, cx);
        self.close_signature();
        let generation = self.lsp_status.connection.as_ref().unwrap().generation;
        let symbols = crate::state::symbols::SymbolSession::new(
            kind,
            self.navigation.checkpoint(&self.documents, generation),
        );
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        self.popup = Some(Session {
            state: Popup::indexing(max),
            actions: Vec::new(),
            files: None,
            tabs: None,
            symbols: Some(symbols),
            typescript: None,
            branches: None,
            scroll: UniformListScrollHandle::new(),
            query_scroll: Cell::default(),
            query_dragging: false,
            usages: None,
            everywhere: None,
            test_subject_paths: Vec::new(),
        });
        cx.notify();
    }
    pub(crate) fn query_pointer(
        &mut self,
        position: Point<Pixels>,
        extend: bool,
        clicks: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(utf16) = self.character_index_for_point(position, window, cx) else {
            return;
        };
        self.commit_composition();
        if let Some(input) = &mut self.line_input {
            let byte = input.buffer.utf16_offset_to_byte(utf16);
            input.select_pointer(byte, extend, clicks);
        }
        self.reset_caret(cx);
    }

    pub fn picker_ready(&self) -> bool {
        self.popup.as_ref().is_some_and(|popup| {
            popup
                .files
                .as_ref()
                .is_none_or(|files| files.shown_index.is_some())
                && popup
                    .typescript
                    .as_ref()
                    .is_none_or(|rows| !rows.is_empty())
        })
    }
    pub(crate) fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut context = self.action_context();
        // Switching providers preserves the context behind the query.
        if self.popup.is_some() {
            self.close_popup(window, cx);
            context = self.action_context();
        }
        let (state, actions) = crate::state::popup::palette(
            &context,
            cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize,
        );
        self.begin_popup(true, window, cx);
        self.popup = Some(Session {
            state,
            actions,
            tabs: None,
            symbols: None,
            typescript: None,
            branches: None,
            files: None,
            scroll: UniformListScrollHandle::new(),
            query_scroll: Cell::default(),
            query_dragging: false,
            usages: None,
            everywhere: None,
            test_subject_paths: Vec::new(),
        });
        cx.notify();
    }
    pub(crate) fn open_tab_switcher(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(popup) = &mut self.popup
            && popup.tabs.is_some()
        {
            popup.state.key(if forward { "down" } else { "up" });
            if let Some(row) = popup.state.selected {
                popup.scroll.scroll_to_item(row, ScrollStrategy::Top);
            }
            cx.notify();
            return;
        }
        if self.documents.tabs.is_empty() {
            return;
        }
        if self.popup.is_some() {
            self.close_popup(window, cx);
        }
        let mut documents: Vec<_> = self.documents.tabs.iter().collect();
        documents.sort_by_key(|doc| {
            (
                Some(doc.id) != self.documents.active,
                std::cmp::Reverse(doc.last_activation),
            )
        });
        let items = documents
            .iter()
            .map(|doc| Item {
                text: doc.tab_label(&self.picker_path_label(&doc.path)),
                enabled: true,
            })
            .collect();
        let ids = documents.iter().map(|doc| doc.id).collect();
        let mut state = Popup::list_only(
            items,
            cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize,
        );
        state.key(if forward { "down" } else { "up" });
        let scroll = UniformListScrollHandle::new();
        if let Some(row) = state.selected {
            scroll.scroll_to_item(row, ScrollStrategy::Top);
        }
        self.begin_popup(false, window, cx);
        self.popup = Some(Session {
            state,
            actions: Vec::new(),
            files: None,
            symbols: None,
            typescript: None,
            branches: None,
            tabs: Some(TabSession {
                ids,
                control_held: window.modifiers().control,
            }),
            scroll,
            query_scroll: Cell::default(),
            query_dragging: false,
            usages: None,
            everywhere: None,
            test_subject_paths: Vec::new(),
        });
        cx.notify();
    }
    pub(crate) fn popup_modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(popup) = &mut self.popup else {
            return;
        };
        let Some(tabs) = &mut popup.tabs else {
            return;
        };
        let released = tabs.control_held && !event.modifiers.control;
        tabs.control_held = event.modifiers.control;
        if released {
            let effect = popup.state.key("enter");
            self.popup_effect(effect, window, cx);
        }
    }
    pub(crate) fn open_recent_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.popup.is_some() {
            self.close_popup(window, cx);
        }
        let root = self.project_root.clone().unwrap_or_default();
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        let index = self.recent_files_index(root.clone(), max);
        self.begin_popup(true, window, cx);
        self.popup = Some(Session {
            state: index.initial.clone(),
            actions: Vec::new(),
            tabs: None,
            symbols: None,
            typescript: None,
            branches: None,
            files: Some(FileSession {
                recent: true,
                root,
                requested_query: Some(String::new()),
                shown_index: Some(index.clone()),
                index: Some(index),
                request: 0,
                work_cancelled: Arc::new(AtomicBool::new(false)),
            }),
            scroll: UniformListScrollHandle::new(),
            query_scroll: Cell::default(),
            query_dragging: false,
            usages: None,
            everywhere: None,
            test_subject_paths: Vec::new(),
        });
        cx.notify();
    }

    fn picker_path_label(&self, path: &Path) -> String {
        self.scratch_label(path).unwrap_or_else(|| {
            self.project_root
                .as_deref()
                .and_then(|root| path.strip_prefix(root).ok())
                .or_else(|| {
                    path.strip_prefix(self.canonical_file_operation_root.as_deref()?)
                        .ok()
                })
                .unwrap_or(path)
                .to_string_lossy()
                .into_owned()
        })
    }

    pub(crate) fn recent_files_index(&self, root: PathBuf, max: usize) -> Arc<Files> {
        let paths = self
            .documents
            .recent
            .keys()
            .map(|key| {
                let path = key.path();
                if self
                    .scratches_root
                    .as_deref()
                    .and_then(|root| crate::state::scratch::relative(root, path))
                    .is_some()
                {
                    path.to_owned()
                } else {
                    path.strip_prefix(&root).unwrap_or(path).to_owned()
                }
            })
            .collect();
        Arc::new(Files::with_labels(root, paths, max, |path| {
            self.picker_path_label(path)
        }))
    }
    pub(crate) fn open_go_to_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.popup.is_some() {
            self.close_popup(window, cx);
        }
        self.begin_popup(true, window, cx);
        self.popup = Some(Session {
            state: Popup::input_only(),
            actions: Vec::new(),
            tabs: None,
            symbols: None,
            typescript: None,
            branches: None,
            files: None,
            scroll: UniformListScrollHandle::new(),
            query_scroll: Cell::default(),
            query_dragging: false,
            usages: None,
            everywhere: None,
            test_subject_paths: Vec::new(),
        });
        cx.notify();
    }
    fn line_target(&self) -> Option<LineColumn> {
        let doc = self.documents.active()?;
        let buffer = doc.buffer.as_ref()?;
        let (line, _) = buffer.line_col(doc.selections.selections[0].head);
        LineColumn::parse(&self.line_input.as_ref()?.text(), line)
    }
    fn accept_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .popup
            .as_ref()
            .is_some_and(|popup| popup.branches.is_some())
        {
            self.accept_branch_name(window, cx);
            return;
        }
        let Some(target) = self.line_target() else {
            return;
        };
        let doc = self.documents.active().unwrap();
        let Some(buffer) = &doc.buffer else {
            return;
        };
        let id = doc.id;
        let byte = target.byte(buffer);
        self.sync_navigation_history();
        if let Some(origin) = crate::state::navigation::Location::active(&self.documents) {
            self.history.jumped(
                origin.clone(),
                crate::state::navigation::Location {
                    key: origin.key,
                    byte,
                },
            );
        }
        self.close_popup(window, cx);
        self.place_navigation(id, byte, cx);
    }
    pub(crate) fn begin_popup(
        &mut self,
        with_input: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_menu(cx);
        self.close_status_popover(cx);
        self.diagnostic_hover.hide();
        self.tooltips.hide_on_input();
        if with_input {
            self.open_line_input(window, cx);
        }
        self.focus_region(FocusRegion::Query, window, cx);
        self.popup_generation += 1;
        self.recent_locations = None;
        self.paste_history = None;
        self.move_symbol = None;
    }
    pub(crate) fn show_branch_popup(
        &mut self,
        branches: crate::state::vcs::BranchSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::state::vcs::Page;
        let max_rows = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        let state = match branches.page {
            Page::Branches => Popup::new(branches.items(), max_rows),
            Page::Actions(_) => Popup::list_only(branches.items(), max_rows),
            Page::Name(_) => Popup::input_only(),
        };
        if self.popup.is_some() {
            self.close_popup(window, cx);
        }
        self.begin_popup(state.mode != Mode::ListOnly, window, cx);
        self.popup = Some(Session {
            state,
            actions: Vec::new(),
            files: None,
            tabs: None,
            symbols: None,
            typescript: None,
            branches: Some(branches),
            scroll: UniformListScrollHandle::new(),
            query_scroll: Cell::default(),
            query_dragging: false,
            usages: None,
            everywhere: None,
            test_subject_paths: Vec::new(),
        });
        self.sync_popup(cx);
        cx.notify();
    }
    pub(crate) fn close_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let scope_site = self.scope_picker().map(|picker| picker.site);
        if scope_site.is_some() {
            self.diff.owned_popup = None;
        }
        self.clear_postfix_expression();
        self.popup_generation += 1;
        self.recent_locations = None;
        self.paste_history = None;
        self.move_symbol = None;
        self.popup = None;
        self.close_line_input(cx);
        if let Some(site) = scope_site {
            self.focus_scope_picker_opener(site, window, cx);
        } else {
            self.focus_editor(window, cx);
        }
    }
    pub(crate) fn open_quick_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.project_root.clone() else {
            return;
        };
        if self.popup.is_some() {
            self.close_popup(window, cx);
        }
        self.begin_popup(true, window, cx);
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        let index = self
            .quick_open_index
            .as_ref()
            .filter(|index| index.root == root)
            .cloned();
        let state = index
            .as_ref()
            .map_or_else(|| Popup::indexing(max), |index| index.initial.clone());
        self.popup = Some(Session {
            state,
            actions: Vec::new(),
            tabs: None,
            symbols: None,
            typescript: None,
            branches: None,
            files: Some(FileSession {
                recent: false,
                root: root.clone(),
                requested_query: index.as_ref().map(|_| String::new()),
                shown_index: index.clone(),
                index: index.clone(),
                request: 0,
                work_cancelled: Arc::new(AtomicBool::new(false)),
            }),
            scroll: UniformListScrollHandle::new(),
            query_scroll: Cell::default(),
            query_dragging: false,
            usages: None,
            everywhere: None,
            test_subject_paths: Vec::new(),
        });
        cx.notify();
        self.ensure_quick_open_index(root, index, cx);
    }
    pub(crate) fn ensure_quick_open_index(
        &mut self,
        root: PathBuf,
        index: Option<Arc<Files>>,
        cx: &mut Context<Self>,
    ) {
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        let walk = (cx.entity_id(), root.clone());
        if !cx.default_global::<IndexWalks>().0.insert(walk.clone()) {
            return;
        }
        self.file_index_generation += 1;
        cx.spawn(async move |this, cx| {
            let indexed = cx
                .background_executor()
                .spawn(async move {
                    tempest_project::index_files_with_skipped(&root).map(|(paths, skipped)| {
                        if let Some(index) = index
                            && index.paths == paths
                            && index.skipped == skipped
                        {
                            return index;
                        }
                        let mut files = Files::new(root, paths, max);
                        files.skipped = skipped;
                        Arc::new(files)
                    })
                })
                .await;
            cx.update(|cx| {
                cx.global_mut::<IndexWalks>().0.remove(&walk);
            });
            let _ = this.update(cx, |this, cx| {
                cx.notify();
                if this.project_root.as_ref() != Some(&walk.1) {
                    return;
                }
                match indexed {
                    Ok(index) => {
                        let changed = this
                            .quick_open_index
                            .as_ref()
                            .is_none_or(|previous| !Arc::ptr_eq(previous, &index));
                        this.quick_open_index = Some(index.clone());
                        this.search_everywhere_indexed(changed, false);
                        if let Some(files) = this.popup.as_mut().and_then(|p| p.files.as_mut())
                            && !files.recent
                            && files.root == index.root
                        {
                            let changed = files
                                .index
                                .as_ref()
                                .is_none_or(|old| old.paths != index.paths);
                            files.index = Some(index);
                            if changed {
                                files.requested_query = None;
                                this.popup_match_generation += 1;
                                files.request = this.popup_match_generation;
                            }
                        }
                    }
                    Err(error) => {
                        eprintln!("quick open index: {error}");
                        this.search_everywhere_indexed(false, true);
                        this.move_symbol_index_failed(&walk.1);
                        if let Some(popup) = &mut this.popup
                            && popup.files.as_ref().is_some_and(|files| {
                                !files.recent && files.root == walk.1 && files.index.is_none()
                            })
                        {
                            popup.state = Popup::new(Vec::new(), max);
                        }
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn index_walk_roots<'a>(
        &self,
        cx: &'a Context<Self>,
    ) -> impl Iterator<Item = &'a Path> {
        let owner = cx.entity_id();
        cx.try_global::<IndexWalks>()
            .into_iter()
            .flat_map(|walks| &walks.0)
            .filter_map(move |(id, root)| (*id == owner).then_some(root.as_path()))
    }

    pub(crate) fn sync_popup(&mut self, cx: &mut Context<Self>) {
        if self.owned_popup().is_some() {
            self.sync_owned_popup(cx);
            return;
        }
        if self.everywhere().is_some() {
            self.sync_search_everywhere(cx);
            return;
        }
        if self
            .popup
            .as_ref()
            .is_some_and(|popup| popup.usages.is_some())
        {
            self.sync_usages_popup(cx);
            return;
        }
        if self.attach_picker_live() {
            return self.sync_attach_picker();
        }
        if self.recent_locations().is_some() {
            self.sync_recent_locations(cx);
            return;
        }
        if self.paste_history().is_some() {
            self.sync_paste_history(cx);
            return;
        }
        if self.move_symbol().is_some() {
            self.sync_move_symbol(cx);
            return;
        }
        self.sync_symbol_query(cx);
        self.request_branch_catalog(cx);
        let sync = self.vcs_sync_operation();
        let (Some(popup), Some(input)) = (&mut self.popup, &self.line_input) else {
            return;
        };
        let query = input.text();
        if let Some(branches) = &mut popup.branches {
            branches.set_sync(&mut popup.state, sync);
            branches.filter(&mut popup.state, &query);
        } else if let Some(files) = &mut popup.files {
            if files.requested_query.as_ref() != Some(&query)
                && let Some(index) = files.index.clone()
            {
                files.work_cancelled.store(true, Ordering::Relaxed);
                files.work_cancelled = Arc::new(AtomicBool::new(false));
                let cancelled = files.work_cancelled.clone();
                files.requested_query = Some(query.clone());
                self.popup_match_generation += 1;
                files.request = self.popup_match_generation;
                let request = files.request;
                let session_generation = self.popup_generation;
                cx.spawn(async move |this, cx| {
                    let (index, result) = cx
                        .background_executor()
                        .spawn(async move {
                            let result = index
                                .matching_cancellable(&query, || cancelled.load(Ordering::Relaxed));
                            (index, result)
                        })
                        .await;
                    if let Some(result) = result {
                        let _ = this.update(cx, |this, cx| {
                            this.apply_file_matches(session_generation, request, index, result, cx)
                        });
                    }
                })
                .detach();
            }
        } else if popup
            .symbols
            .as_ref()
            .is_none_or(|s| s.kind == crate::state::symbols::SymbolList::Targets)
        {
            popup.state.filter(&query);
        }
        if let Some(row) = popup.state.selected {
            popup.scroll.scroll_to_item(row, ScrollStrategy::Top);
        }
    }
    pub(crate) fn apply_file_matches(
        &mut self,
        session: u64,
        request: u64,
        index: Arc<Files>,
        mut result: Popup,
        cx: &mut Context<Self>,
    ) {
        if self.popup_generation != session {
            return;
        }
        let Some(popup) = &mut self.popup else {
            return;
        };
        let Some(files) = &mut popup.files else {
            return;
        };
        if files.request != request
            || self
                .line_input
                .as_ref()
                .is_none_or(|input| input.text() != result.query())
        {
            return;
        }
        if let Some(input) = &self.line_input {
            crate::measurement::record(|m| {
                m.results_applied(
                    crate::state::measurement::Target::LineInput {
                        session,
                        revision: input.revision,
                        generation: self.input.composition_generation,
                    },
                    crate::measurement::now(),
                )
            });
        }
        if popup.state.query() == result.query()
            && let Some(row) = popup.state.selected
        {
            let selected = &popup.state.items[popup.state.filtered[row].index].text;
            if let Some(row) = result
                .filtered
                .iter()
                .position(|matched| &result.items[matched.index].text == selected)
            {
                result.select(row);
            }
        }
        files.shown_index = Some(index);
        popup.state = result;
        if let Some(row) = popup.state.selected {
            popup.scroll.scroll_to_item(row, ScrollStrategy::Top);
        }
        cx.notify();
    }
    pub(crate) fn popup_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.owned_popup().is_some() {
            return self.owned_popup_key(event, window, cx);
        }
        if self.everywhere().is_some() {
            return self.search_everywhere_key(event, window, cx);
        }
        if self
            .popup
            .as_ref()
            .is_some_and(|popup| popup.usages.is_some())
        {
            return self.usages_popup_key(event, window, cx);
        }
        if self.attach_picker_live()
            && let Some(handled) = self.attach_picker_key(event, window, cx)
        {
            return handled;
        }
        if self.recent_locations().is_some() {
            return self.recent_locations_key(event, window, cx);
        }
        if self.paste_history().is_some() {
            return self.paste_history_key(event, window, cx);
        }
        if self.move_symbol().is_some() {
            return self.move_symbol_key(event, window, cx);
        }
        let key = event.keystroke.key.as_str();
        if self
            .popup
            .as_ref()
            .is_some_and(|popup| popup.tabs.is_some())
            && key == "tab"
            && event.keystroke.modifiers.control
        {
            return false;
        }
        self.picker_key(key, window, cx)
    }

    pub(crate) fn picker_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(
            key,
            "up" | "down" | "pageup" | "pagedown" | "enter" | "escape" | "tab"
        ) {
            return false;
        }
        if key == "enter"
            && self
                .line_input
                .as_ref()
                .is_some_and(|i| i.composition().is_some())
        {
            self.commit_composition();
            self.reset_caret(cx);
            return true;
        }
        self.sync_popup(cx);
        if self.popup.as_ref().unwrap().state.mode == Mode::InputOnly {
            match key {
                "enter" => self.accept_line(window, cx),
                "escape" => self.close_popup(window, cx),
                _ => {}
            }
            return true;
        }
        let effect = self.popup.as_mut().unwrap().state.key(key);
        self.popup_effect(effect, window, cx);
        true
    }
    fn popup_effect(&mut self, effect: Effect, window: &mut Window, cx: &mut Context<Self>) {
        match effect {
            Effect::Move => {
                if let Some(popup) = &mut self.popup
                    && let Some(row) = popup.state.selected
                {
                    popup.scroll.scroll_to_item(row, ScrollStrategy::Top);
                }
            }
            Effect::Close => self.close_popup(window, cx),
            Effect::Accept(index) => {
                if matches!(self.owned_popup(), Some(Owned::ScratchLanguage)) {
                    return self.choose_scratch_language(index, window, cx);
                }
                if self.move_symbol().is_some() {
                    return self.accept_move_symbol_row(index, window, cx);
                }
                if self.attach_picker_live() {
                    return self.accept_attach_picker_row(index, window, cx);
                }
                let popup = self.popup.as_ref().unwrap();
                if popup.branches.is_some() {
                    self.accept_branch_row(index, window, cx);
                } else if let Some(symbols) = &popup.symbols {
                    if symbols.kind == crate::state::symbols::SymbolList::Siblings {
                        self.accept_sibling(index, window, cx);
                        return;
                    }
                    if symbols.kind != crate::state::symbols::SymbolList::Targets {
                        self.accept_symbol(index, window, cx);
                        return;
                    }
                    if symbols.ticket.as_ref().is_none_or(|ticket| {
                        !symbols
                            .slot
                            .accepts(ticket, &self.symbol_target_current(&symbols.origin))
                    }) {
                        return;
                    }
                    let target = symbols.rows[index].target.clone();
                    let generation = symbols.origin.generation;
                    self.close_popup(window, cx);
                    let origin = self.navigation.checkpoint(&self.documents, generation);
                    self.navigate_symbol_target(origin, target, cx);
                } else if let Some(rows) = &popup.typescript {
                    let tsdk = rows[index].tsdk.clone();
                    self.close_popup(window, cx);
                    self.choose_typescript_version(&tsdk, cx);
                } else if let Some(tabs) = &popup.tabs {
                    let id = tabs.ids[index];
                    self.close_popup(window, cx);
                    self.switch_document(id, window, cx);
                } else if let Some(files) = &popup.files {
                    // A pending match must never accept the previous query's row.
                    if self
                        .line_input
                        .as_ref()
                        .is_none_or(|input| input.text() != popup.state.query())
                    {
                        return;
                    }
                    let Some(listing) = &files.shown_index else {
                        return;
                    };
                    let path = files.root.join(&listing.paths[index]);
                    self.close_popup(window, cx);
                    self.open_document(path, cx);
                } else if let Some(path) = popup.test_subject_paths.get(index).cloned() {
                    self.close_popup(window, cx);
                    self.open_document(path, cx);
                } else {
                    let id = popup.actions[index];
                    self.close_popup(window, cx);
                    // The next render restores conditional handlers before dispatch.
                    self.popup_action = Some(id);
                }
            }
            _ => {}
        }
        cx.notify();
    }
    pub(crate) fn popup_row(&self, row: usize, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let popup = self.popup.as_ref().unwrap();
        if let Some(everywhere) = &popup.everywhere {
            return self.search_everywhere_row(everywhere, row, a, cx);
        }
        if let Some(usages) = &popup.usages {
            return self.usages_popup_row(usages, row, a, cx);
        }
        let matched = &popup.state.filtered[row];
        let item = &popup.state.items[matched.index];
        let selected = popup.state.selected == Some(row);
        let c = &a.theme.color;
        let s = &a.scales;
        let tab = popup
            .tabs
            .as_ref()
            .and_then(|tabs| self.documents.get(tabs.ids[matched.index]));
        let path = popup
            .files
            .as_ref()
            .and_then(|files| {
                let index = files.shown_index.as_ref()?;
                Some(files.root.join(&index.paths[matched.index]))
            })
            .or_else(|| tab.map(|doc| doc.path.clone()))
            .or_else(|| popup.test_subject_paths.get(matched.index).cloned());
        let shortcut = popup.actions.get(matched.index).and_then(|id| {
            crate::actions::effective_keymap(cx)
                .effective_shortcut(*id)
                .map(|key| key.text())
        });
        let version_row = popup.typescript.as_ref().map(|rows| &rows[matched.index]);
        let disabled_reason = (!item.enabled
            && popup.actions.get(matched.index) == Some(&ActionId::ReformatCode))
        .then(|| self.rust_reformat_disabled_reason())
        .flatten();
        div()
            .id(("picker-row", row))
            .debug_selector(move || format!("picker-row-{row}"))
            .h(length(s.metric.picker_row_height))
            .w_full()
            .px(length(s.metric.menu_row_padding_x))
            .flex()
            .items_center()
            .justify_between()
            .gap(length(s.metric.menu_shortcut_gap))
            .rounded(length(s.radius.sm))
            .when(selected, |el| el.bg(color(c.fill_selected)))
            .text_color(color(if item.enabled {
                c.text_primary
            } else {
                c.text_disabled
            }))
            .child(
                if let Some(symbol) = popup
                    .symbols
                    .as_ref()
                    .and_then(|symbols| symbols.rows.get(matched.index))
                {
                    symbol_label(
                        symbol,
                        &matched.matched.positions,
                        popup.state.query().is_empty(),
                        a,
                    )
                } else if popup.symbols.is_some() {
                    div()
                        .text_color(color(c.text_muted))
                        .child(state_text(item.text.clone()))
                        .into_any_element()
                } else if let Some(path) = path {
                    file_label(
                        &item.text,
                        &path,
                        &matched.matched.positions,
                        selected,
                        tab.is_some_and(|doc| doc.read_only_reason.is_some()),
                        a,
                    )
                } else if let Some(metadata) = version_row.and_then(|row| row.metadata.as_ref()) {
                    div()
                        .flex()
                        .min_w(length(s.space.step_0))
                        .gap(length(s.space.step_2))
                        .child(div().flex_shrink_0().child(item.text.clone()))
                        .child(
                            div()
                                .min_w(length(s.space.step_0))
                                .truncate()
                                .text_color(color(if item.enabled {
                                    c.text_secondary
                                } else {
                                    c.text_disabled
                                }))
                                .child(metadata.clone()),
                        )
                        .into_any_element()
                } else {
                    highlight(&item.text, &matched.matched.positions, item.enabled, a)
                        .into_any_element()
                },
            )
            .children(shortcut.map(|text| {
                let selector = format!("picker-shortcut-{text}");
                div()
                    .debug_selector(move || selector.clone())
                    .flex_shrink_0()
                    .text_color(color(if !item.enabled {
                        c.text_disabled
                    } else if selected {
                        c.text_secondary
                    } else {
                        c.text_muted
                    }))
                    .font_features(crate::theme_adapter::tabular_figures())
                    .child(text)
            }))
            .children(version_row.and_then(|row| row.annotation()).map(|text| {
                div()
                    .flex_shrink_0()
                    .text_color(color(if item.enabled {
                        c.text_muted
                    } else {
                        c.text_disabled
                    }))
                    .child(text)
            }))
            .when(self.attach_picker_live(), |el| {
                el.children(self.attach_picker_detail(matched.index, a))
            })
            .children(self.attach_picker_perf_paint(matched.index))
            .when(item.enabled, |el| {
                el.on_hover(cx.listener(move |this, hovered, _, cx| {
                    if *hovered {
                        this.popup.as_mut().unwrap().state.select(row);
                        cx.notify();
                    }
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        let popup = this.popup.as_mut().unwrap();
                        popup.state.select(row);
                        let effect = popup.state.key("enter");
                        this.popup_effect(effect, window, cx);
                    }),
                )
            })
            .when_some(disabled_reason, |el, reason| {
                self.tooltips.anchor(
                    &format!("picker-row-{row}"),
                    crate::state::tooltip::Content::Text(reason.to_owned()),
                    el,
                    a,
                )
            })
            .into_any_element()
    }
    pub(crate) fn render_popup(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let popup = self.popup.as_ref()?;
        if self.owned_popup().is_some() {
            return self.render_owned_popup(a, window, cx);
        }
        if popup.usages.is_some() {
            return self.render_usages_popup(popup, a, window, cx);
        }
        if self.recent_locations().is_some() {
            return self.render_recent_locations(popup, a, window, cx);
        }
        if self.paste_history().is_some() {
            return self.render_paste_history(popup, a, window, cx);
        }
        if self.move_symbol().is_some() {
            return self.render_move_symbol(popup, a, window, cx);
        }
        self.render_picker_popup(a, window, cx)
    }

    pub(crate) fn render_picker_popup(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let popup = self.popup.as_ref()?;
        let scratch = matches!(self.owned_popup(), Some(Owned::ScratchLanguage));
        let s = &a.scales;
        let c = &a.theme.color;
        let input_only = popup.state.mode == Mode::InputOnly;
        let list_only = popup.state.mode == Mode::ListOnly;
        let everywhere = popup.everywhere.as_ref();
        let sibling_anchor = self.sibling_anchor();
        let size = window.viewport_size();
        let width = if everywhere.is_some() {
            s.metric.search_everywhere_width.min(size.width.into())
        } else if popup.branches.is_some() {
            s.metric.vcs_popup_width.min(size.width.into())
        } else if input_only {
            s.metric.go_to_line_width
        } else if scratch || !popup.test_subject_paths.is_empty() || sibling_anchor.is_some() {
            s.metric.picker_width.min(size.width.into())
        } else if list_only && popup.typescript.is_none() {
            s.metric.switcher_width
        } else {
            s.metric.picker_width
        };
        let (count, state) = everywhere.map_or_else(
            || (popup.state.filtered.len(), popup.state.state()),
            |session| {
                let count = session.model.rows.len();
                (
                    count,
                    if count == 0 {
                        ListState::NoResults
                    } else {
                        ListState::Results
                    },
                )
            },
        );
        let anchor = self.vcs.bounds.get();
        let (left, top) = if let Some(anchor) = sibling_anchor {
            (
                anchor
                    .left()
                    .min(size.width - length(width))
                    .max(Pixels::ZERO),
                anchor.bottom(),
            )
        } else if popup.branches.is_some() && anchor.width > 0. {
            (
                length(anchor.x.min(f32::from(size.width) - width)),
                length(anchor.y + anchor.height),
            )
        } else {
            (
                (size.width - length(width)) / 2.,
                length((f32::from(size.height) * s.metric.picker_top_fraction).round()),
            )
        };
        let max_rows = if let Some(session) = everywhere {
            let available = f32::from(size.height - top)
                - s.metric.picker_input_height
                - s.metric.search_everywhere_tab_height
                - 2. * s.metric.menu_inset;
            let fit = (available / s.metric.picker_row_height) as usize;
            if session.model.tab == crate::state::search_everywhere::Tab::All {
                fit
            } else {
                fit.min(s.metric.picker_max_rows as usize)
            }
        } else {
            s.metric.picker_max_rows as usize
        };
        let rows = count.max(1).min(max_rows.max(1));
        let (top, rows) = if let Some(anchor) = sibling_anchor {
            let inset = length(s.metric.menu_inset) * 2.;
            let row = length(s.metric.picker_row_height);
            let height = row * rows as f32 + inset;
            let below = size.height - anchor.bottom();
            let above = anchor.top();
            let flip = height > below && above > below;
            let available = if flip { above } else { below };
            let fit = ((available - inset) / row) as usize;
            let rows = rows.min(fit.max(1));
            let height = row * rows as f32 + inset;
            let top = if flip {
                anchor.top() - height
            } else {
                anchor.bottom()
            };
            (top.min(size.height - height).max(Pixels::ZERO), rows)
        } else {
            (top, rows)
        };
        let panel = div()
            .id("picker-panel")
            .debug_selector(move || {
                if scratch {
                    "scratch-language-picker"
                } else {
                    "picker-panel"
                }
                .into()
            })
            .absolute()
            .left(left)
            .top(top)
            .w(length(width))
            .rounded(length(s.radius.md))
            .bg(color(c.surface_raised))
            .shadow(shadow(a.theme.shadow.popover))
            .border(length(a.theme.shadow.popover.ring.width))
            .border_color(color(a.theme.shadow.popover.ring.color))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .children(popup.typescript.as_ref().map(|_| {
                div()
                    .id("typescript-picker-title")
                    .h(length(s.metric.picker_input_height))
                    .px(length(s.metric.menu_row_padding_x))
                    .flex()
                    .items_center()
                    .border_b(length(s.border.hairline))
                    .border_color(color(c.border_default))
                    .text_color(color(c.text_primary))
                    .child(ActionId::SelectTypeScriptVersion.spec().title)
            }))
            .children((!list_only).then(|| {
                div()
                    .id("picker-input")
                    .debug_selector(|| "picker-input".into())
                    .relative()
                    .mx(length(-a.theme.shadow.popover.ring.width))
                    .mt(length(-a.theme.shadow.popover.ring.width))
                    .h(length(s.metric.picker_input_height))
                    .border_b(length(s.border.hairline))
                    .border_color(color(c.border_default))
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
                            if let Some(popup) = &mut this.popup {
                                popup.query_dragging = true;
                            }
                        }),
                    )
                    .child(if scratch {
                        self.owned_popup_query("Choose scratch language", false, cx)
                            .into_any_element()
                    } else {
                        self.line_input_element(cx).into_any_element()
                    })
            }))
            .children(everywhere.map(|session| self.search_everywhere_tabs(session, a, cx)))
            .children(everywhere.and_then(|session| self.perf_search_everywhere_paint(session)))
            .child(
                div()
                    .px(length(
                        s.metric.menu_inset - a.theme.shadow.popover.ring.width,
                    ))
                    .pt(length(
                        s.metric.menu_inset
                            - if list_only {
                                a.theme.shadow.popover.ring.width
                            } else {
                                s.space.step_0
                            },
                    ))
                    .pb(length(
                        s.metric.menu_inset - a.theme.shadow.popover.ring.width,
                    ))
                    .child(
                        div()
                            .relative()
                            .h(length(rows as f32 * s.metric.picker_row_height))
                            .when(state == ListState::Results, |el| {
                                el.child(
                                    uniform_list(
                                        "picker-list",
                                        count,
                                        cx.processor(
                                            |this, range: std::ops::Range<usize>, _, cx| {
                                                let a = cx.global::<ThemeAdapter>();
                                                range
                                                    .map(|row| this.popup_row(row, a, cx))
                                                    .collect()
                                            },
                                        ),
                                    )
                                    .size_full()
                                    .track_scroll(&popup.scroll),
                                )
                                .when(count > rows, |el| {
                                    el.child(
                                        Scrollbar::vertical(&popup.scroll)
                                            .mode(ScrollbarMode::Hover)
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
                                    )
                                })
                            })
                            .when(state == ListState::Indexing, |el| {
                                el.child(
                                    div()
                                        .h_full()
                                        .px(length(s.metric.menu_row_padding_x))
                                        .flex()
                                        .items_center()
                                        .gap(length(s.space.step_1_5))
                                        .text_color(color(c.text_muted))
                                        .child(
                                            svg()
                                                .path("icons/loader-circle.svg")
                                                .size(length(s.metric.icon_sm))
                                                .text_color(color(c.status_busy))
                                                .with_animation(
                                                    "picker-spinner",
                                                    Animation::new(
                                                        std::time::Duration::from_secs_f32(
                                                            s.motion.spinner_period_ms / 1000.,
                                                        ),
                                                    )
                                                    .repeat(),
                                                    |icon, delta| {
                                                        icon.with_transformation(
                                                            crate::theme_adapter::rotation(delta),
                                                        )
                                                    },
                                                ),
                                        )
                                        .child(state_text(if let Some(symbols) = &popup.symbols {
                                            symbols.state_row()
                                        } else {
                                            "Indexing files…"
                                        })),
                                )
                            })
                            .when(input_only || state == ListState::NoResults, |el| {
                                el.child(
                                    div()
                                        .h_full()
                                        .px(length(s.metric.menu_row_padding_x))
                                        .flex()
                                        .items_center()
                                        .text_color(color(c.text_muted))
                                        .child(state_text(if let Some(session) = everywhere {
                                            match (
                                                session.model.tab,
                                                session.model.query.is_empty(),
                                            ) {
                                                (
                                                    crate::state::search_everywhere::Tab::All,
                                                    true,
                                                ) => "No recent files",
                                                (
                                                    crate::state::search_everywhere::Tab::Text,
                                                    true,
                                                ) => "Type text to search",
                                                _ => "No results",
                                            }
                                            .to_owned()
                                        } else if let Some(branches) = &popup.branches {
                                            if input_only {
                                                branches
                                                    .name_message(popup.state.query())
                                                    .unwrap_or("Press Enter to create the branch")
                                                    .to_owned()
                                            } else {
                                                "No matching branches".to_owned()
                                            }
                                        } else if input_only {
                                            self.line_target().map_or_else(
                                                || "Type a line number, or line:column".to_owned(),
                                                |target| {
                                                    format!(
                                                        "Go to line {}, column {}",
                                                        target.line, target.column
                                                    )
                                                },
                                            )
                                        } else if let Some(symbols) = &popup.symbols {
                                            symbols.state_row().to_owned()
                                        } else if popup.files.is_some() {
                                            "No matching files".to_owned()
                                        } else {
                                            "No matching commands".to_owned()
                                        })),
                                )
                            }),
                    ),
            );
        let panel = panel.children(popup.files.as_ref().and_then(|files| {
            let skipped = files.index.as_ref()?.skipped;
            (skipped > 0).then(|| {
                div()
                    .id("picker-unreadable-note")
                    .debug_selector(|| "picker-unreadable-note".into())
                    .px(length(s.metric.menu_row_padding_x))
                    .h(length(s.metric.picker_row_height))
                    .flex()
                    .items_center()
                    .text_color(color(c.text_muted))
                    .child(format!(
                        "{skipped} {} could not be read",
                        if skipped == 1 { "entry" } else { "entries" }
                    ))
            })
        }));
        Some(
            div()
                .id("picker-overlay")
                .absolute()
                .size_full()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_popup(window, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_popup(window, cx);
                    }),
                )
                .child(panel)
                .into_any_element(),
        )
    }
}
pub(crate) fn symbol_label(
    row: &crate::state::symbols::Row,
    positions: &[std::ops::Range<usize>],
    unfiltered: bool,
    a: &ThemeAdapter,
) -> AnyElement {
    use crate::state::symbols::{Ink, glyph};
    let c = &a.theme.color;
    let s = &a.scales;
    let (icon, tint) = row.kind.map_or(("icons/file-code.svg", c.file_ts), |kind| {
        let (icon, ink) = glyph(kind);
        (
            icon,
            match ink {
                Ink::Type => a.theme.syntax.color_for("type"),
                Ink::Keyword => a.theme.syntax.color_for("keyword"),
                Ink::Function => a.theme.syntax.color_for("function"),
                Ink::Property => a.theme.syntax.color_for("property"),
                Ink::Constant => a.theme.syntax.color_for("constant"),
                Ink::Variable => a.theme.syntax.color_for("variable"),
            },
        )
    });
    div()
        .flex_1()
        .min_w(length(s.space.step_0))
        .flex()
        .items_center()
        .pl(length(if unfiltered {
            row.depth as f32 * s.metric.tree_indent
        } else {
            s.space.step_0
        }))
        .gap(length(s.space.step_1_5))
        .child(
            div()
                .debug_selector(move || format!("symbol-glyph-{icon}"))
                .flex_shrink_0()
                .child(
                    svg()
                        .path(icon)
                        .size(length(s.metric.icon_md))
                        .text_color(color(tint)),
                ),
        )
        .child(
            div()
                .debug_selector(|| "symbol-name".into())
                .child(highlight(&row.name, positions, true, a)),
        )
        .child(
            div()
                .debug_selector(|| "symbol-secondary".into())
                .min_w(length(s.space.step_0))
                .overflow_hidden()
                .text_ellipsis()
                .text_size(length(if row.kind.is_some() {
                    s.typography.ui_sm.size
                } else {
                    s.typography.code_sm.size
                }))
                .text_color(color(c.text_muted))
                .when(row.kind.is_none(), |el| {
                    el.font_family(a.scales.font.code.family.clone())
                })
                .child(if unfiltered && row.byte.is_some() {
                    String::new()
                } else {
                    row.secondary.clone()
                }),
        )
        .into_any_element()
}
pub(crate) fn file_label(
    text: &str,
    path: &std::path::Path,
    positions: &[std::ops::Range<usize>],
    selected: bool,
    read_only: bool,
    a: &ThemeAdapter,
) -> AnyElement {
    use crate::state::tree::{FileTint, file_glyph};
    let (icon, tint) = file_glyph(path);
    let c = &a.theme.color;
    let s = &a.scales;
    let tint = match tint {
        FileTint::TypeScript => c.file_ts,
        FileTint::Tsx => c.file_tsx,
        FileTint::JavaScript => c.file_js,
        FileTint::Json => c.file_json,
        FileTint::Default => c.file_default,
    };
    let (directory, name) = text.rsplit_once('/').unwrap_or(("", text));
    let offset = text.len() - name.len();
    let local = |start: usize, len: usize| {
        positions
            .iter()
            .filter_map(|r| {
                let left = r.start.max(start);
                let right = r.end.min(start + len);
                (left < right).then_some(left.saturating_sub(start)..right.saturating_sub(start))
            })
            .collect::<Vec<_>>()
    };
    div()
        .flex_1()
        .min_w(length(s.space.step_0))
        .flex()
        .items_center()
        .gap(length(s.space.step_1_5))
        .child(
            svg()
                .path(icon)
                .flex_shrink_0()
                .size(length(s.metric.icon_md))
                .text_color(color(tint)),
        )
        .child(
            div()
                .flex_1()
                .min_w(length(s.space.step_0))
                .flex()
                .items_center()
                .gap(length(s.space.step_0_5))
                .child(div().flex_shrink_0().child(highlight(
                    name,
                    &local(offset, name.len()),
                    true,
                    a,
                )))
                .child(
                    div()
                        .min_w(length(s.space.step_0))
                        .text_ellipsis_start()
                        .overflow_hidden()
                        .text_size(length(s.typography.ui_sm.size))
                        .line_height(length(s.typography.ui_sm.line))
                        .text_color(color(if selected {
                            c.text_secondary
                        } else {
                            c.text_muted
                        }))
                        .child(highlight(directory, &local(0, directory.len()), true, a)),
                )
                .children(read_only.then(|| {
                    svg()
                        .path("icons/lock.svg")
                        .debug_selector(|| "picker-tab-lock".into())
                        .flex_shrink_0()
                        .size(length(s.metric.tab_lock))
                        .text_color(color(c.text_muted))
                })),
        )
        .into_any_element()
}

pub(crate) fn highlight(
    text: &str,
    positions: &[std::ops::Range<usize>],
    enabled: bool,
    a: &ThemeAdapter,
) -> StyledText {
    let highlights = positions
        .iter()
        .map(|range| {
            (
                range.clone(),
                HighlightStyle {
                    color: Some(color(if enabled {
                        a.theme.color.picker_match
                    } else {
                        a.theme.color.picker_match_disabled
                    })),
                    font_weight: Some(crate::theme_adapter::weight(
                        &a.scales.typography.ui_md_strong,
                    )),
                    ..Default::default()
                },
            )
        })
        .collect::<Vec<_>>();
    StyledText::new(text.to_owned()).with_highlights(highlights)
}

/// Paint and register from the actual query row, including its horizontal scroll.
pub(crate) struct QueryPaint<'a> {
    pub input: &'a crate::state::line_input::LineInput,
    pub placeholder: &'a str,
    pub scroll: &'a Cell<f32>,
    pub target: crate::state::measurement::Target,
}

pub(crate) fn paint_query(
    view: &Foundation,
    query: QueryPaint<'_>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> Bounds<Pixels> {
    paint_query_with_ellipsis(view, query, bounds, window, cx, false)
}

pub(crate) fn paint_query_with_ellipsis(
    view: &Foundation,
    query: QueryPaint<'_>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
    ellipsis: bool,
) -> Bounds<Pixels> {
    let input = query.input;
    let a = cx.global::<ThemeAdapter>();
    let s = &a.scales;
    let c = &a.theme.color;
    let (buffer, selections) = input.visible_snapshot();
    let value = buffer.serialize();
    let empty = value.is_empty();
    let text = if empty {
        query.placeholder.to_owned()
    } else {
        value
    };
    let shaped = window.text_system().shape_line(
        text.clone().into(),
        length(s.typography.ui_md.size),
        &[TextRun {
            len: text.len(),
            font: a.font(false, &s.typography.ui_md, false),
            color: color(if empty { c.text_muted } else { c.text_primary }),
            background_color: None,
            underline: None,
            strikethrough: None,
        }],
        None,
    );
    let selection = selections.selections[0];
    let head = shaped.x_for_index(selection.head);
    let padding = length(
        if matches!(
            query.target,
            crate::state::measurement::Target::FindField { .. }
        ) {
            s.metric.find_field_padding_x
        } else {
            s.metric.picker_input_padding_x
        },
    );
    let width = (bounds.size.width - padding * 2. - length(s.metric.caret_width))
        .max(length(s.space.step_0));
    let previous = length(query.scroll.get());
    let scroll = previous
        .min(head)
        .max(head - width)
        .max(length(s.space.step_0));
    query.scroll.set(scroll.into());
    let origin = bounds.origin
        + point(
            padding - scroll,
            (bounds.size.height - length(s.typography.ui_md.line)) / 2.,
        );
    let text_bounds = Bounds::new(
        origin,
        size(
            bounds.size.width - padding * 2.,
            length(s.typography.ui_md.line),
        ),
    );
    let clip = Bounds::new(
        bounds.origin + point(padding, length(s.space.step_0)),
        size(bounds.size.width - padding * 2., bounds.size.height),
    );
    let zero = length(s.space.step_0);
    let line = length(s.typography.ui_md.line);
    let radius = length(s.radius.xs);
    let hairline = length(s.border.hairline);
    let caret_width = length(s.metric.caret_width);
    let selection_color = color(c.editor_selection);
    let ink = color(c.text_primary);
    let caret_color = color(c.editor_caret);
    let focused = view
        .text_target()
        .is_some_and(|target| std::ptr::eq(target, input));
    let caret_visible = focused && view.caret_visible(cx);
    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
        if focused && !selection.is_empty() {
            let range = selection.range();
            let left = shaped.x_for_index(range.start);
            let right = shaped.x_for_index(range.end);
            window.paint_quad(quad(
                Bounds::new(origin + point(left, zero), size(right - left, line)),
                radius,
                selection_color,
                zero,
                selection_color,
                BorderStyle::Solid,
            ));
        }
        shaped
            .paint(origin, line, TextAlign::Left, None, window, cx)
            .expect("picker text paint");
        #[cfg(test)]
        if matches!(
            query.target,
            crate::state::measurement::Target::LineInput { .. }
        ) {
            crate::attach_picker_tests::record_painted_query(cx, &text);
        }
        if let Some(mark) = input.composition() {
            let left = shaped.x_for_index(mark.range.start);
            let right = shaped.x_for_index(mark.range.start + mark.text.len());
            window.paint_quad(fill(
                Bounds::new(
                    origin + point(left, line - hairline),
                    size(right - left, hairline),
                ),
                ink,
            ));
        }
        if caret_visible {
            window.paint_quad(fill(
                Bounds::new(origin + point(head, zero), size(caret_width, line)),
                caret_color,
            ));
        }
    });
    let ellipsis_left = ellipsis && scroll > zero;
    let ellipsis_right = ellipsis && shaped.width - scroll > clip.size.width;
    if ellipsis_left || ellipsis_right {
        let glyph = crate::ime::shape_field_text("…".into(), ink, window, cx);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for x in [
                ellipsis_left.then_some(clip.left() - glyph.width),
                ellipsis_right.then_some(clip.right()),
            ]
            .into_iter()
            .flatten()
            {
                glyph
                    .paint(point(x, origin.y), line, TextAlign::Left, None, window, cx)
                    .expect("picker ellipsis paint");
            }
        });
    }
    #[cfg(test)]
    QUERY_PAINT.with(|paint| *paint.borrow_mut() = (text, ellipsis_left, ellipsis_right));
    let at = crate::measurement::now();
    crate::measurement::record(|m| m.edit_painted(query.target, at));
    text_bounds
}

#[cfg(test)]
thread_local! {
    pub(crate) static QUERY_PAINT: std::cell::RefCell<(String, bool, bool)> = const {
        std::cell::RefCell::new((String::new(), false, false))
    };
}
