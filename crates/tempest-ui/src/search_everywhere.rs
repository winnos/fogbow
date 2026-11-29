//! A picker session over the existing file, workspace symbol, palette and text searches.
use crate::{
    actions,
    find_window::OccurrencePosition,
    foundation::Foundation,
    popup::{self, Session as PopupSession},
    state::{
        actions::{ActionContext, ActionId},
        lsp::{Answer as LanguageAnswer, Command, Query},
        popup::Files,
        requests::{Current, Slot, Ticket},
        search_everywhere::{
            ActionRows, Answer, FileRows, Model, Row, SourceState, TEXT_MIN_CHARS, TEXT_TAB_CAP,
            Tab, TextRow, TextRows,
        },
        symbols::{self, SymbolList},
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tempest_project::{SearchRequest, search_project_with_overlay};
use tempest_text::Buffer;

const NEEDS_SERVER: &str = "Needs a running language server";
const NEEDS_PROJECT: &str = "Open a project to search its files";

pub(crate) fn preserve_pending_shift_release(window: &mut Window, cx: &Context<Foundation>) {
    cx.observe_pending_input(window, |_, window, cx| {
        let lone_shift = matches!(
            window.pending_input_keystrokes(),
            Some([stroke]) if stroke.key == "shift" && stroke.modifiers == Modifiers::none()
        );
        if lone_shift && window.modifiers() == Modifiers::none() {
            // GPUI 0.3.12 arms the chord before delivering the release to modifier listeners.
            // By the end of this event its physical modifier state is clear, so delivering
            // the release again reaches those listeners without producing another stroke.
            let capslock = window.capslock();
            window.defer(cx, move |window, cx| {
                if window.modifiers() == Modifiers::none() {
                    window.dispatch_event(
                        PlatformInput::ModifiersChanged(ModifiersChangedEvent {
                            modifiers: Modifiers::none(),
                            capslock,
                        }),
                        cx,
                    );
                }
            });
        }
    })
    .detach();
}

pub(crate) fn register(
    el: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    el.when(
        ActionId::SearchEverywhere.spec().enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::SearchEverywhere, window, cx| {
                    this.open_search_everywhere(window, cx);
                }),
            )
        },
    )
}

#[derive(Default)]
struct Cancellation(Arc<AtomicBool>);

impl Drop for Cancellation {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub(crate) struct Session {
    pub model: Model,
    file_work: Option<Cancellation>,
    text_work: Option<Cancellation>,
    // A dropped task drops the reply receiver, which cancels the LSP request.
    symbol_work: Option<Task<()>>,
    symbol_slot: Slot,
    symbol_connection: Option<(u64, Option<u64>)>,
    started_index: bool,
    index_failed: bool,
}

impl Session {
    pub(crate) fn layout(&mut self, scroll: &UniformListScrollHandle, cx: &App) {
        let metrics = &cx.global::<ThemeAdapter>().scales.metric;
        self.model
            .layout(metrics.search_everywhere_section_rows as usize);
        if let Some(row) = self.model.selected {
            scroll.scroll_to_item(row, ScrollStrategy::Top);
        }
    }

    fn reset_query_work(&mut self) {
        self.file_work = None;
        self.text_work = None;
        self.symbol_work = None;
        self.symbol_slot.cancel();
    }
}

impl Foundation {
    pub(crate) fn open_search_everywhere(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.popup.is_some() || self.input_composition().is_some() {
            return;
        }
        self.close_completion();
        self.close_signature();
        self.stop_hover_documentation();
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        let (ranked, ids) = crate::state::popup::palette(&self.action_context(), max);
        let root = self.project_root.clone().unwrap_or_default();
        let recent = Arc::new(Files::new(root.clone(), self.recent_file_paths(&root), max));
        self.begin_popup(true, window, cx);
        let popup = PopupSession::empty(max);
        let mut everywhere = Session {
            model: Model::new(recent, ActionRows { ids, ranked }),
            file_work: None,
            text_work: None,
            symbol_work: None,
            symbol_slot: Slot::default(),
            symbol_connection: None,
            started_index: false,
            index_failed: false,
        };
        everywhere.layout(&popup.scroll, cx);
        self.popup = Some(PopupSession {
            everywhere: Some(everywhere),
            ..popup
        });
        cx.notify();
    }

    pub(crate) fn everywhere(&self) -> Option<&Session> {
        self.popup.as_ref()?.everywhere.as_ref()
    }

    pub(crate) fn everywhere_mut(&mut self) -> Option<&mut Session> {
        self.popup.as_mut()?.everywhere.as_mut()
    }

    pub(crate) fn sync_search_everywhere(&mut self, cx: &mut Context<Self>) {
        let Some(query) = self.line_input.as_ref().map(|input| input.text()) else {
            return;
        };
        let current = self.symbol_current(SymbolList::Workspace);
        let popup = self.popup.as_mut().unwrap();
        let session = popup.everywhere.as_mut().unwrap();
        let changed_query = session.model.set_query(query);
        if changed_query {
            session.reset_query_work();
        }
        let tab = session.model.tab;
        let query = &session.model.query;
        let all = tab == Tab::All && !query.is_empty();
        let text_limit = match tab {
            Tab::All if query.chars().count() >= TEXT_MIN_CHARS => Some(
                cx.global::<ThemeAdapter>()
                    .scales
                    .metric
                    .search_everywhere_section_rows as usize
                    + 1,
            ),
            Tab::Text if !query.is_empty() => Some(TEXT_TAB_CAP),
            _ => None,
        };
        let filter_actions =
            (all || tab == Tab::Actions) && session.model.actions.ranked.query() != query;
        if filter_actions {
            session.model.actions.ranked.filter(query);
        }
        if changed_query || filter_actions {
            session.layout(&popup.scroll, cx);
        }
        if all || tab == Tab::Files {
            self.sync_everywhere_files(cx);
        }
        if all || matches!(tab, Tab::Symbols | Tab::Classes) {
            self.sync_everywhere_symbols(current, cx);
        }
        if let Some(limit) = text_limit {
            self.sync_everywhere_text(limit, cx);
        }
    }

    fn sync_everywhere_files(&mut self, cx: &mut Context<Self>) {
        let root = self.project_root.clone();
        let index = self
            .quick_open_index
            .as_ref()
            .filter(|index| Some(&index.root) == root.as_ref())
            .cloned();
        let popup_generation = self.popup_generation;
        let popup = self.popup.as_mut().unwrap();
        let session = popup.everywhere.as_mut().unwrap();
        if !matches!(session.model.files, SourceState::Idle) {
            return;
        }
        let Some(root) = root else {
            session.model.files = SourceState::Unavailable(NEEDS_PROJECT);
            session.layout(&popup.scroll, cx);
            return;
        };
        if !session.started_index {
            session.started_index = true;
            self.ensure_quick_open_index(root, index.clone(), cx);
        }
        let popup = self.popup.as_mut().unwrap();
        let session = popup.everywhere.as_mut().unwrap();
        session.model.files = if session.index_failed && index.is_none() {
            SourceState::Unavailable("Could not index files")
        } else {
            SourceState::Loading
        };
        session.layout(&popup.scroll, cx);
        let Some(index) = index else { return };
        let generation = session.model.generation;
        let query = session.model.query.clone();
        let work = Cancellation::default();
        let cancel = work.0.clone();
        session.file_work = Some(work);
        cx.spawn(async move |this, cx| {
            let worker_cancel = cancel.clone();
            let (index, ranked) = cx
                .background_executor()
                .spawn(async move {
                    let ranked = index
                        .matching_cancellable(&query, || worker_cancel.load(Ordering::Relaxed));
                    (index, ranked)
                })
                .await;
            if let Some(ranked) = ranked
                && !cancel.load(Ordering::Relaxed)
            {
                let _ = this.update(cx, |this, cx| {
                    this.apply_everywhere_answer(
                        popup_generation,
                        generation,
                        Answer::Files(SourceState::Ready(FileRows { index, ranked })),
                        cx,
                    );
                });
            }
        })
        .detach();
    }

    pub(crate) fn search_everywhere_indexed(&mut self, changed: bool, failed: bool) {
        if let Some(session) = self.everywhere_mut() {
            session.index_failed = failed;
            if changed || (failed && session.file_work.is_none()) {
                session.file_work = None;
                session.model.files = SourceState::Idle;
            }
        }
    }

    fn sync_everywhere_symbols(&mut self, current: Current, cx: &mut Context<Self>) {
        let available = self.lsp_session.is_some()
            && self
                .lsp_status
                .connection
                .as_ref()
                .is_some_and(|conn| conn.capabilities.workspace_symbol);
        let root = self
            .canonical_file_operation_root
            .as_ref()
            .or(self.project_root.as_ref())
            .cloned()
            .unwrap_or_default();
        let popup_generation = self.popup_generation;
        let popup = self.popup.as_mut().unwrap();
        let session = popup.everywhere.as_mut().unwrap();
        let connection = (current.session, current.generation);
        if session.symbol_connection != Some(connection) {
            session.symbol_work = None;
            session.symbol_connection = Some(connection);
            session.symbol_slot.cancel();
            session.model.symbols = SourceState::Idle;
        }
        if !matches!(session.model.symbols, SourceState::Idle) {
            return;
        }
        let query = session.model.query.clone();
        session.model.symbols = if !available {
            SourceState::Unavailable(NEEDS_SERVER)
        } else if query.is_empty() {
            SourceState::Unavailable("Type a symbol name")
        } else {
            SourceState::Loading
        };
        session.layout(&popup.scroll, cx);
        if !matches!(session.model.symbols, SourceState::Loading) {
            return;
        }
        let generation = session.model.generation;
        let ticket = session.symbol_slot.begin(&current);
        let delay = cx
            .global::<ThemeAdapter>()
            .scales
            .motion
            .find_searching_delay_ms;
        session.symbol_work = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(delay as u64))
                .await;
            let (reply, incoming) = tokio::sync::oneshot::channel();
            let sent = this
                .update(cx, |this, cx| {
                    if !this.everywhere_symbol_current(popup_generation, generation, &ticket) {
                        return false;
                    }
                    this.sync_language_server(cx);
                    let Some(lsp) = &this.lsp_session else {
                        return false;
                    };
                    lsp.send(Command::Request {
                        key: None,
                        version: 0,
                        generation: ticket.generation,
                        query: Query::WorkspaceSymbols { text: query },
                        reply,
                    });
                    true
                })
                .unwrap_or(false);
            if !sent {
                return;
            }
            let rows = match incoming.await {
                Ok(Ok(LanguageAnswer::WorkspaceSymbols { rows, .. })) => {
                    SourceState::Ready(symbols::workspace_rows(rows, &root))
                }
                _ => SourceState::Unavailable("Could not search workspace symbols"),
            };
            let _ = this.update(cx, |this, cx| {
                if this.everywhere_symbol_current(popup_generation, generation, &ticket) {
                    this.apply_everywhere_answer(
                        popup_generation,
                        generation,
                        Answer::Symbols(rows),
                        cx,
                    );
                }
            });
        }));
    }

    fn everywhere_symbol_current(&self, popup: u64, generation: u64, ticket: &Ticket) -> bool {
        self.popup_generation == popup
            && self.everywhere().is_some_and(|session| {
                session.model.generation == generation
                    && session
                        .symbol_slot
                        .accepts(ticket, &self.symbol_current(SymbolList::Workspace))
            })
    }

    fn sync_everywhere_text(&mut self, limit: usize, cx: &mut Context<Self>) {
        let root = self.project_root.clone();
        let popup_generation = self.popup_generation;
        let popup = self.popup.as_mut().unwrap();
        let session = popup.everywhere.as_mut().unwrap();
        let needs_search = match &session.model.text {
            SourceState::Idle => true,
            SourceState::Ready(text) => text.limit < limit && text.rows.len() == text.limit,
            _ => false,
        };
        if !needs_search {
            return;
        }
        let Some(root) = root else {
            session.model.text = SourceState::Unavailable(NEEDS_PROJECT);
            session.layout(&popup.scroll, cx);
            return;
        };
        let request = SearchRequest {
            root: root.clone(),
            pattern: session.model.query.clone(),
            options: Default::default(),
            include: Vec::new(),
            exclude: Vec::new(),
            include_node_modules: false,
            replace_with: None,
        };
        let generation = session.model.generation;
        let work = Cancellation::default();
        let cancel = work.0.clone();
        session.text_work = Some(work);
        session.model.text = SourceState::Loading;
        session.layout(&popup.scroll, cx);
        let overlays = self
            .documents
            .tabs
            .iter()
            .filter_map(|doc| {
                if !doc.valid_utf8
                    || doc.mode != crate::state::file_policy::FileMode::Normal
                    || doc.view.is_some()
                {
                    return None;
                }
                let path = doc.key()?.path().strip_prefix(&root).ok()?;
                Some((path.to_owned(), doc.buffer.as_ref()?.snapshot()))
            })
            .collect();
        let delay = cx
            .global::<ThemeAdapter>()
            .scales
            .motion
            .find_window_search_delay_ms;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(delay as u64))
                .await;
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let text = cx
                .background_executor()
                .spawn(async move { text_rows(&request, overlays, &cancel, limit) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.apply_everywhere_answer(popup_generation, generation, Answer::Text(text), cx);
            });
        })
        .detach();
    }

    pub(crate) fn apply_everywhere_answer(
        &mut self,
        popup_generation: u64,
        generation: u64,
        answer: Answer,
        cx: &mut Context<Self>,
    ) {
        if self.popup_generation != popup_generation {
            return;
        }
        let Some(popup) = &mut self.popup else { return };
        let Some(session) = &mut popup.everywhere else {
            return;
        };
        if self
            .line_input
            .as_ref()
            .is_none_or(|input| input.text() != session.model.query)
            || !session.model.accept(generation, answer)
        {
            return;
        }
        session.layout(&popup.scroll, cx);
        cx.notify();
    }

    pub(crate) fn switch_everywhere_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        let Some(popup) = &mut self.popup else { return };
        let Some(session) = &mut popup.everywhere else {
            return;
        };
        session.model.switch_tab(tab);
        popup.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.sync_search_everywhere(cx);
        let popup = self.popup.as_mut().unwrap();
        popup.everywhere.as_mut().unwrap().layout(&popup.scroll, cx);
        cx.notify();
    }

    pub(crate) fn search_everywhere_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        if matches!(key, "enter" | "escape" | "tab")
            && self
                .line_input
                .as_ref()
                .is_some_and(|input| input.composition().is_some())
        {
            if key == "escape" {
                self.clear_composition();
            } else {
                self.commit_composition();
            }
            self.sync_search_everywhere(cx);
            self.reset_caret(cx);
            window.notify_text_input_changed(&self.focus_handle);
            return true;
        }
        match key {
            "escape" => self.close_popup(window, cx),
            "tab" if event.keystroke.modifiers.control => return false,
            "tab" => self.switch_everywhere_tab(
                self.everywhere()
                    .unwrap()
                    .model
                    .tab
                    .next(event.keystroke.modifiers.shift),
                cx,
            ),
            "enter" if event.keystroke.modifiers.shift => {
                self.accept_everywhere_in_other_split(window, cx);
            }
            "enter" => {
                self.sync_search_everywhere(cx);
                if let Some(row) = self.everywhere().unwrap().model.selected_row() {
                    self.accept_everywhere(row, window, cx);
                }
            }
            "up" | "down" | "pageup" | "pagedown" => {
                self.sync_search_everywhere(cx);
                let popup = self.popup.as_mut().unwrap();
                let model = &mut popup.everywhere.as_mut().unwrap().model;
                let count = if key.starts_with("page") {
                    let height = popup.scroll.0.borrow().base_handle.bounds().size.height;
                    let row = cx.global::<ThemeAdapter>().scales.metric.picker_row_height;
                    ((f32::from(height) / row) as usize).max(1)
                } else {
                    1
                };
                model.move_selection(key.ends_with("up"), count);
                if let Some(row) = model.selected {
                    popup.scroll.scroll_to_item(row, ScrollStrategy::Top);
                }
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    fn accept_everywhere(&mut self, row: Row, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.everywhere() else {
            return;
        };
        let model = &session.model;
        match row {
            Row::More(tab) => self.switch_everywhere_tab(tab, cx),
            Row::Result {
                source: Tab::Files,
                index,
            } => {
                let path = everywhere_file_path(model.file_rows().unwrap(), index);
                self.close_popup(window, cx);
                self.open_document(path, cx);
            }
            Row::Result {
                source: Tab::Classes | Tab::Symbols,
                index,
            } => {
                let current = self.symbol_current(SymbolList::Workspace);
                if session.symbol_connection != Some((current.session, current.generation)) {
                    return;
                }
                let target = model.symbols.ready().unwrap()[index].target.clone();
                self.close_popup(window, cx);
                let request = self
                    .navigation
                    .checkpoint(&self.documents, current.generation.unwrap_or_default());
                self.navigate_symbol_target(request, target, cx);
            }
            Row::Result {
                source: Tab::Actions,
                index,
            } => {
                let id = model.actions.ids[model.actions.ranked.filtered[index].index];
                self.close_popup(window, cx);
                self.popup_action = Some(id);
            }
            Row::Result {
                source: Tab::Text,
                index,
            } => {
                let hit = &model.text.ready().unwrap().rows[index];
                let Some(root) = &self.project_root else {
                    return;
                };
                let path = root.join(hit.path.as_ref());
                let range = hit.matched.range.clone();
                let position = OccurrencePosition::Bytes(hit.matched.line, hit.matched.column);
                let matched = Arc::from(hit.matched.matched.as_str());
                self.close_popup(window, cx);
                self.open_occurrence(path, range, position, matched, window, cx);
            }
            _ => {}
        }
    }

    fn accept_everywhere_in_other_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_search_everywhere(cx);
        let Some(session) = self.everywhere() else {
            return;
        };
        let model = &session.model;
        let Some(row) = model.selected_row() else {
            return;
        };
        let path = match row {
            Row::Result {
                source: Tab::Files,
                index,
            } => everywhere_file_path(model.file_rows().unwrap(), index),
            Row::Result {
                source: Tab::Text,
                index,
            } => {
                let Some(root) = &self.project_root else {
                    return;
                };
                root.join(model.text.ready().unwrap().rows[index].path.as_ref())
            }
            Row::Result {
                source: Tab::Classes | Tab::Symbols,
                index,
            } => {
                let current = self.symbol_current(SymbolList::Workspace);
                if session.symbol_connection != Some((current.session, current.generation)) {
                    return;
                }
                model.symbols.ready().unwrap()[index]
                    .target
                    .key
                    .path()
                    .to_owned()
            }
            _ => {
                self.accept_everywhere(row, window, cx);
                return;
            }
        };
        self.close_popup(window, cx);
        self.open_document_in_other_split(path, window, cx);
    }

    pub(crate) fn search_everywhere_tabs(
        &self,
        session: &Session,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Div {
        let s = &a.scales;
        let c = &a.theme.color;
        div()
            .flex()
            .items_center()
            .h(length(s.metric.search_everywhere_tab_height))
            .px(length(s.metric.menu_inset))
            .border_b(length(s.border.hairline))
            .border_color(color(c.border_default))
            .overflow_hidden()
            .children(Tab::ORDER.map(|tab| {
                div()
                    .id(("search-everywhere-tab", tab as usize))
                    .debug_selector(move || format!("search-everywhere-tab-{}", tab.title()))
                    .h_full()
                    .flex()
                    .items_center()
                    .px(length(s.metric.dock_tab_padding_x))
                    .border_b(length(s.border.indicator))
                    .border_color(color(c.surface_raised))
                    .text_size(length(s.typography.ui_sm.size))
                    .text_color(color(c.text_muted))
                    .hover(|el| el.bg(color(c.fill_hover)))
                    .when(session.model.tab == tab, |el| {
                        el.bg(color(c.fill_active))
                            .border_color(color(c.accent_fg))
                            .text_color(color(c.accent_fg))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.commit_composition();
                            this.switch_everywhere_tab(tab, cx);
                        }),
                    )
                    .child(tab.title())
            }))
    }

    pub(crate) fn search_everywhere_row(
        &self,
        session: &Session,
        index: usize,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> AnyElement {
        let model = &session.model;
        let row = model.rows[index];
        let selected = model.selected == Some(index);
        let selectable = model.selectable(row);
        let s = &a.scales;
        let c = &a.theme.color;
        let mut shortcut = None;
        let content = match row {
            Row::Heading(tab) => div()
                .text_size(length(s.typography.ui_sm.size))
                .text_color(color(c.text_muted))
                .child(tab.title())
                .into_any_element(),
            Row::State(_, message) => div()
                .text_color(color(c.text_muted))
                .child(message)
                .into_any_element(),
            Row::More(tab) => div()
                .text_color(color(c.accent_fg))
                .child(format!("More {}", tab.title().to_lowercase()))
                .into_any_element(),
            Row::Result {
                source: Tab::Files,
                index,
            } => {
                let files = model.file_rows().unwrap();
                let hit = &files.ranked.filtered[index];
                popup::file_label(
                    &files.ranked.items[hit.index].text,
                    &files.index.paths[hit.index],
                    &hit.matched.positions,
                    selected,
                    false,
                    a,
                )
            }
            Row::Result {
                source: Tab::Classes | Tab::Symbols,
                index,
            } => {
                let symbol = &model.symbols.ready().unwrap()[index];
                let matched = crate::state::fuzzy::match_candidate(&model.query, &symbol.name);
                popup::symbol_label(
                    symbol,
                    matched.as_ref().map_or(&[], |hit| hit.positions.as_slice()),
                    false,
                    a,
                )
            }
            Row::Result {
                source: Tab::Actions,
                index,
            } => {
                let hit = &model.actions.ranked.filtered[index];
                let item = &model.actions.ranked.items[hit.index];
                shortcut = actions::effective_keymap(cx)
                    .effective_shortcut(model.actions.ids[hit.index])
                    .map(|key| key.text());
                popup::highlight(&item.text, &hit.matched.positions, item.enabled, a)
                    .into_any_element()
            }
            Row::Result {
                source: Tab::Text,
                index,
            } => {
                let hit = &model.text.ready().unwrap().rows[index];
                div()
                    .flex_1()
                    .min_w(length(s.space.step_0))
                    .flex()
                    .items_center()
                    .gap(length(s.metric.menu_shortcut_gap))
                    .child(
                        div()
                            .flex_1()
                            .min_w(length(s.space.step_0))
                            .truncate()
                            .font_family(s.font.code.family.clone())
                            .text_size(length(s.typography.code_sm.size))
                            .child(popup::highlight(
                                &hit.matched.preview,
                                std::slice::from_ref(&hit.matched.preview_match),
                                true,
                                a,
                            )),
                    )
                    .child(
                        div()
                            .max_w(length(s.metric.find_window_tab_max_width))
                            .truncate()
                            .text_size(length(s.typography.ui_sm.size))
                            .text_color(color(if selected {
                                c.text_secondary
                            } else {
                                c.text_muted
                            }))
                            .child(format!("{}:{}", hit.path.display(), hit.matched.line + 1)),
                    )
                    .into_any_element()
            }
            Row::Result {
                source: Tab::All, ..
            } => unreachable!(),
        };
        let generation = model.generation;
        div()
            .id(("search-everywhere-row", index))
            .debug_selector(move || format!("search-everywhere-row-{index}"))
            .h(length(s.metric.picker_row_height))
            .w_full()
            .px(length(s.metric.menu_row_padding_x))
            .flex()
            .items_center()
            .justify_between()
            .gap(length(s.metric.menu_shortcut_gap))
            .rounded(length(s.radius.sm))
            .when(selected, |el| el.bg(color(c.fill_selected)))
            .text_color(color(if selectable {
                c.text_primary
            } else {
                c.text_disabled
            }))
            .child(content)
            .children(shortcut.map(|text| {
                div()
                    .flex_shrink_0()
                    .text_color(color(if selectable {
                        if selected {
                            c.text_secondary
                        } else {
                            c.text_muted
                        }
                    } else {
                        c.text_disabled
                    }))
                    .child(text)
            }))
            .when(selectable, |el| {
                el.on_hover(cx.listener(move |this, hovered, _, cx| {
                    if *hovered
                        && let Some(session) = this.everywhere_mut()
                        && session.model.generation == generation
                        && session.model.rows.get(index) == Some(&row)
                    {
                        session.model.selected = Some(index);
                        cx.notify();
                    }
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.commit_composition();
                        this.sync_search_everywhere(cx);
                        if this.everywhere().is_some_and(|session| {
                            session.model.generation == generation
                                && session.model.rows.get(index) == Some(&row)
                                && session.model.selectable(row)
                        }) {
                            this.accept_everywhere(row, window, cx);
                        }
                    }),
                )
            })
            .into_any_element()
    }
}

fn everywhere_file_path(files: &FileRows, index: usize) -> PathBuf {
    files
        .index
        .root
        .join(&files.index.paths[files.ranked.filtered[index].index])
}

fn text_rows(
    request: &SearchRequest,
    overlays: HashMap<PathBuf, Buffer>,
    cancel: &AtomicBool,
    limit: usize,
) -> SourceState<TextRows> {
    let rows = Mutex::new(Vec::new());
    let result = search_project_with_overlay(
        request,
        &|path| overlays.get(path).map(Buffer::snapshot),
        cancel,
        &|file| {
            let mut rows = rows.lock().unwrap();
            let needed = limit.saturating_sub(rows.len());
            let path = Arc::new(file.path);
            rows.extend(
                file.matches
                    .into_iter()
                    .take(needed)
                    .map(|matched| TextRow {
                        path: path.clone(),
                        matched,
                    }),
            );
            if rows.len() == limit {
                cancel.store(true, Ordering::Relaxed);
            }
        },
    );
    if result.is_ok() {
        let mut rows = rows.into_inner().unwrap();
        rows.sort_by(|a, b| {
            (&a.path, a.matched.range.start).cmp(&(&b.path, b.matched.range.start))
        });
        SourceState::Ready(TextRows { rows, limit })
    } else {
        SourceState::Unavailable("Could not search project text")
    }
}
