//! Centre symbol pickers reuse the query input, request tickets and navigation path.
use crate::{
    foundation::Foundation,
    state::{
        actions::ActionId,
        lsp::{Answer, Command, Query},
        requests::{Anchor, Current},
        symbols::{Status, Structure, SymbolList},
    },
};
use gpui::{Context, Window};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

impl Foundation {
    pub fn symbol_picker_results(&self) -> Option<(usize, String)> {
        let popup = self.popup.as_ref()?;
        let symbols = popup.symbols.as_ref()?;
        (symbols.status == Status::Ready)
            .then(|| (symbols.rows.len(), popup.state.query().to_owned()))
    }
    pub fn open_file_structure(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !ActionId::FileStructure
            .spec()
            .enabled(&self.action_context(), true)
        {
            return false;
        }
        self.flush_pending_command(cx);
        self.begin_symbol_popup(SymbolList::Structure, window, cx);
        self.sync_symbols(window, cx);
        true
    }
    pub fn open_workspace_symbols(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !ActionId::GoToSymbol
            .spec()
            .enabled(&self.action_context(), true)
        {
            return false;
        }
        self.flush_pending_command(cx);
        self.begin_symbol_popup(SymbolList::Workspace, window, cx);
        self.sync_workspace_query(cx);
        true
    }
    pub(crate) fn symbol_current(&self, kind: SymbolList) -> Current {
        if kind == SymbolList::Targets
            && let Some(symbols) = self.popup.as_ref().and_then(|popup| popup.symbols.as_ref())
        {
            return self.symbol_target_current(&symbols.origin);
        }
        let doc = self.documents.active();
        if kind == SymbolList::Workspace {
            return Current {
                session: self.lsp_epoch,
                generation: self.lsp_status.connection.as_ref().map(|c| c.generation),
                document: None,
                version: 0,
                anchor: Anchor::Query(
                    self.line_input
                        .as_ref()
                        .map_or_else(String::new, |input| input.text()),
                ),
            };
        }
        Current {
            session: self.lsp_epoch,
            generation: self.lsp_status.connection.as_ref().map(|c| c.generation),
            document: doc.map(|d| d.id),
            version: doc.map_or(0, |d| d.version),
            anchor: Anchor::None,
        }
    }
    pub(crate) fn sync_symbols(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(symbols) = self.popup.as_ref().and_then(|p| p.symbols.as_ref()) else {
            return;
        };
        let kind = symbols.kind;
        if kind == SymbolList::Siblings {
            if !self.sibling_symbols_current(symbols) {
                self.close_popup(window, cx);
            }
            return;
        }
        if kind == SymbolList::Workspace {
            self.sync_workspace_query(cx);
            return;
        }
        let current = self.symbol_current(kind);
        if let Some(ticket) = &symbols.ticket {
            if ticket.document != current.document {
                self.close_popup(window, cx);
                return;
            }
            if ticket.session != current.session || Some(ticket.generation) != current.generation {
                if kind == SymbolList::Targets {
                    self.close_popup(window, cx);
                } else {
                    self.stop_symbols(cx);
                }
                return;
            }
        }
        if kind == SymbolList::Targets {
            if symbols
                .ticket
                .as_ref()
                .is_some_and(|ticket| !symbols.slot.accepts(ticket, &current))
            {
                self.close_popup(window, cx);
            }
            return;
        }
        let fresh = symbols
            .ticket
            .as_ref()
            .is_some_and(|ticket| symbols.slot.accepts(ticket, &current));
        if !fresh {
            let symbols = self.popup.as_mut().unwrap().symbols.as_mut().unwrap();
            if symbols.request_running {
                symbols.request_cancel.take();
                return;
            }
            self.request_structure(current, cx);
        }
        self.sync_symbol_query(cx);
    }
    fn request_structure(&mut self, current: Current, cx: &mut Context<Self>) {
        self.sync_language_server(cx);
        let Some(doc) = self.documents.active() else {
            return;
        };
        let Some(key) = doc.key().cloned() else {
            return;
        };
        let caret = doc.selections.selections[0].head;
        let max = cx
            .global::<crate::theme_adapter::ThemeAdapter>()
            .scales
            .metric
            .picker_max_rows as usize;
        let popup = self.popup.as_mut().unwrap();
        let symbols = popup.symbols.as_mut().unwrap();
        let ticket = symbols.slot.begin(&current);
        symbols.ticket = Some(ticket.clone());
        symbols.status = Status::Loading;
        symbols.request_running = true;
        symbols.filter_cancelled.store(true, Ordering::Relaxed);
        symbols.filter_query = None;
        symbols.filter_request = symbols.filter_request.wrapping_add(1);
        popup.state = crate::state::popup::Popup::indexing(max);
        let (cancel, cancelled) = tokio::sync::oneshot::channel::<()>();
        symbols.request_cancel = Some(cancel);
        let (reply, incoming) = tokio::sync::oneshot::channel();
        let session = self.popup_generation;
        let Some(lsp) = &self.lsp_session else {
            self.stop_symbols(cx);
            return;
        };
        lsp.send(Command::Request {
            key: Some(key.clone()),
            version: ticket.version,
            generation: ticket.generation,
            query: Query::DocumentSymbols,
            reply,
        });
        cx.spawn(async move |this, cx| {
            let result =
                match futures::future::select(Box::pin(incoming), Box::pin(cancelled)).await {
                    futures::future::Either::Left((
                        Ok(Ok(Answer::DocumentSymbols { nodes, truncated })),
                        _,
                    )) => Some((nodes, truncated)),
                    _ => None,
                };
            let data = if let Some((nodes, truncated)) = result {
                Some(
                    cx.background_executor()
                        .spawn(async move {
                            Arc::new(Structure::new(nodes, key, max, caret, truncated))
                        })
                        .await,
                )
            } else {
                None
            };
            let _ = this.update(cx, |this, cx| {
                if this.popup_generation != session {
                    return;
                }
                let current = this.symbol_current(SymbolList::Structure);
                let Some(popup) = &mut this.popup else {
                    return;
                };
                let Some(symbols) = &mut popup.symbols else {
                    return;
                };
                symbols.request_running = false;
                symbols.request_cancel = None;
                if !symbols.slot.accepts(&ticket, &current) {
                    cx.notify();
                    return;
                }
                match data {
                    Some(data) => {
                        symbols.rows = data.rows.clone();
                        symbols.status = if data.rows.is_empty() {
                            Status::Empty
                        } else {
                            Status::Ready
                        };
                        popup.state = data.initial.clone();
                        symbols.filter_query = Some(String::new());
                        symbols.data = Some(data);
                    }
                    None => {
                        symbols.status = Status::Unavailable;
                        popup.state = crate::state::popup::Popup::new(Vec::new(), max);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(crate) fn sync_symbol_query(&mut self, cx: &mut Context<Self>) {
        if self
            .popup
            .as_ref()
            .and_then(|p| p.symbols.as_ref())
            .is_some_and(|s| s.kind == SymbolList::Workspace)
        {
            self.sync_workspace_query(cx);
            return;
        }
        let Some(query) = self.line_input.as_ref().map(|input| input.text()) else {
            return;
        };
        let Some(popup) = &mut self.popup else {
            return;
        };
        let Some(symbols) = &mut popup.symbols else {
            return;
        };
        if symbols.kind != SymbolList::Structure
            || !matches!(symbols.status, Status::Ready | Status::Empty)
            || symbols.filter_query.as_ref() == Some(&query)
        {
            return;
        }
        symbols.filter_cancelled.store(true, Ordering::Relaxed);
        if symbols.filter_running {
            return;
        }
        let Some(data) = symbols.data.clone() else {
            return;
        };
        symbols.filter_cancelled = Arc::new(AtomicBool::new(false));
        let cancelled = symbols.filter_cancelled.clone();
        symbols.filter_running = true;
        symbols.filter_query = Some(query.clone());
        symbols.filter_request = symbols.filter_request.wrapping_add(1);
        let request = symbols.filter_request;
        let session = self.popup_generation;
        let executor = cx.background_executor().clone();
        #[cfg(test)]
        let gate = FILTER_GATE.with(|gate| gate.borrow_mut().take());
        cx.spawn(async move |this, cx| {
            let result = executor
                .clone()
                .spawn(async move {
                    #[cfg(test)]
                    {
                        FILTER_JOBS.lock().unwrap().push(executor.is_main_thread());
                        if let Some(gate) = gate {
                            let _ = gate.await;
                        }
                    }
                    data.matching(&query, || cancelled.load(Ordering::Relaxed))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.popup_generation != session {
                    return;
                }
                let Some(popup) = &mut this.popup else {
                    return;
                };
                let Some(symbols) = &mut popup.symbols else {
                    return;
                };
                symbols.filter_running = false;
                if symbols.filter_request == request
                    && let Some(result) = result
                    && this
                        .line_input
                        .as_ref()
                        .is_some_and(|input| input.text() == result.query())
                {
                    popup.state = result;
                    if let Some(input) = &this.line_input {
                        crate::measurement::record(|m| {
                            m.results_applied(
                                crate::state::measurement::Target::LineInput {
                                    session,
                                    revision: input.revision,
                                    generation: this.input.composition_generation,
                                },
                                crate::measurement::now(),
                            )
                        });
                    }
                } else {
                    symbols.filter_query = None;
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(crate) fn accept_symbol(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(popup) = &self.popup else {
            return;
        };
        let Some(symbols) = &popup.symbols else {
            return;
        };
        let current = self.symbol_current(symbols.kind);
        if symbols.status != Status::Ready
            || symbols
                .ticket
                .as_ref()
                .is_none_or(|ticket| !symbols.slot.accepts(ticket, &current))
            || self
                .line_input
                .as_ref()
                .is_none_or(|input| input.text() != popup.state.query())
        {
            return;
        }
        let Some(row) = symbols.rows.get(index).cloned() else {
            return;
        };
        if symbols.kind == SymbolList::Workspace {
            let generation = current.generation.unwrap();
            self.close_popup(window, cx);
            let request = self.navigation.checkpoint(&self.documents, generation);
            self.navigate_symbol_target(request, row.target, cx);
            return;
        }
        let id = current.document.unwrap();
        let Some(byte) = row.byte else {
            return;
        };
        self.close_popup(window, cx);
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
        self.place_navigation(id, byte, cx);
        self.tooltips.hide_on_input();
        self.diagnostic_hover.hide();
        self.close_signature();
        self.notify_selection_changed(cx);
    }
    pub(crate) fn stop_symbols(&mut self, cx: &mut Context<Self>) {
        if let Some(popup) = &mut self.popup
            && let Some(symbols) = &mut popup.symbols
            && !matches!(symbols.kind, SymbolList::Targets | SymbolList::Siblings)
            && symbols.status != Status::Unavailable
        {
            symbols.slot.cancel();
            symbols.request_cancel.take();
            symbols.filter_cancelled.store(true, Ordering::Relaxed);
            symbols.status = Status::Unavailable;
            popup.state = crate::state::popup::Popup::new(
                Vec::new(),
                cx.global::<crate::theme_adapter::ThemeAdapter>()
                    .scales
                    .metric
                    .picker_max_rows as usize,
            );
            cx.notify();
        }
    }
    fn sync_workspace_query(&mut self, cx: &mut Context<Self>) {
        let current = self.symbol_current(SymbolList::Workspace);
        let Anchor::Query(query) = current.anchor.clone() else {
            return;
        };
        let Some(popup) = &mut self.popup else {
            return;
        };
        let Some(symbols) = &mut popup.symbols else {
            return;
        };
        if current.generation.is_none() {
            self.stop_symbols(cx);
            return;
        }
        if symbols
            .ticket
            .as_ref()
            .is_some_and(|ticket| symbols.slot.accepts(ticket, &current))
        {
            return;
        }
        if symbols.request_running {
            symbols.slot.cancel();
            symbols.request_cancel.take();
            return;
        }
        let ticket = symbols.slot.begin(&current);
        symbols.ticket = Some(ticket.clone());
        let max = cx
            .global::<crate::theme_adapter::ThemeAdapter>()
            .scales
            .metric
            .picker_max_rows as usize;
        if query.is_empty() {
            symbols.rows = Arc::new(Vec::new());
            popup.state = crate::state::popup::Popup::new(Vec::new(), max);
            popup.state.set_ranked(&query, Vec::new());
            symbols.status = Status::Hint;
            cx.notify();
            return;
        }
        if symbols.status != Status::Waiting {
            symbols.waiting_from = symbols.status;
        }
        symbols.status = Status::Waiting;
        symbols.request_running = true;
        let (cancel, cancelled) = tokio::sync::oneshot::channel::<()>();
        symbols.request_cancel = Some(cancel);
        let session = self.popup_generation;
        let delay = cx
            .global::<crate::theme_adapter::ThemeAdapter>()
            .scales
            .motion
            .find_searching_delay_ms;
        let timer_ticket = ticket.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(delay as u64))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.popup_generation != session {
                    return;
                }
                let current = this.symbol_current(SymbolList::Workspace);
                if let Some(popup) = &mut this.popup
                    && let Some(symbols) = &mut popup.symbols
                    && symbols.status == Status::Waiting
                    && symbols.slot.accepts(&timer_ticket, &current)
                {
                    symbols.status = Status::Searching;
                    if popup.state.state() != crate::state::popup::ListState::Results {
                        popup.state = crate::state::popup::Popup::indexing(max);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        self.sync_language_server(cx);
        let (reply, incoming) = tokio::sync::oneshot::channel();
        let root = self.project_root.clone().unwrap_or_default();
        let Some(lsp) = &self.lsp_session else {
            self.stop_symbols(cx);
            return;
        };
        lsp.send(Command::Request {
            key: None,
            version: 0,
            generation: ticket.generation,
            query: Query::WorkspaceSymbols {
                text: query.clone(),
            },
            reply,
        });
        #[cfg(test)]
        let gate = WORKSPACE_GATE.with(|gate| gate.borrow_mut().take());
        cx.spawn(async move |this, cx| {
            let result =
                match futures::future::select(Box::pin(incoming), Box::pin(cancelled)).await {
                    futures::future::Either::Left((
                        Ok(Ok(Answer::WorkspaceSymbols { rows, .. })),
                        _,
                    )) => Some(rows),
                    _ => None,
                };
            let rows = if let Some(rows) = result {
                let query = query.clone();
                Some(
                    cx.background_executor()
                        .spawn(async move {
                            let rows = crate::state::symbols::workspace_rows(rows, &root);
                            let mut state = crate::state::popup::Popup::new(
                                rows.iter()
                                    .map(|row| crate::state::popup::Item {
                                        text: row.name.clone(),
                                        enabled: true,
                                    })
                                    .collect(),
                                max,
                            );
                            let ranked =
                                rows.iter()
                                    .enumerate()
                                    .map(|(index, row)| crate::state::fuzzy::RankedMatch {
                                        index,
                                        matched: crate::state::fuzzy::match_candidate(
                                            &query, &row.name,
                                        )
                                        .unwrap_or(crate::state::fuzzy::Match {
                                            score: 0,
                                            positions: Vec::new(),
                                        }),
                                    })
                                    .collect();
                            state.set_ranked(&query, ranked);
                            (rows, state)
                        })
                        .await,
                )
            } else {
                None
            };
            #[cfg(test)]
            if let Some(gate) = gate {
                WORKSPACE_ARRIVED.with(|n| n.set(true));
                let _ = gate.await;
            }
            let _ = this.update(cx, |this, cx| {
                if this.popup_generation != session {
                    return;
                }
                let current = this.symbol_current(SymbolList::Workspace);
                let Some(popup) = &mut this.popup else {
                    return;
                };
                let Some(symbols) = &mut popup.symbols else {
                    return;
                };
                symbols.request_running = false;
                symbols.request_cancel = None;
                if !symbols.slot.accepts(&ticket, &current) {
                    cx.notify();
                    return;
                }
                match rows {
                    Some((rows, state)) => {
                        #[cfg(test)]
                        WORKSPACE_APPLIED.with(|applied| applied.borrow_mut().push(query.clone()));
                        symbols.status = if rows.is_empty() {
                            Status::Empty
                        } else {
                            Status::Ready
                        };
                        popup.state = state;
                        symbols.rows = rows;
                        if let Some(input) = &this.line_input {
                            crate::measurement::record(|m| {
                                m.results_applied(
                                    crate::state::measurement::Target::LineInput {
                                        session,
                                        revision: input.revision,
                                        generation: this.input.composition_generation,
                                    },
                                    crate::measurement::now(),
                                )
                            });
                        }
                    }
                    None => {
                        symbols.status = Status::Unavailable;
                        popup.state = crate::state::popup::Popup::new(Vec::new(), max);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
#[cfg(test)]
thread_local! {pub(crate) static FILTER_GATE: std::cell::RefCell<Option<tokio::sync::oneshot::Receiver<()>>> = const {std::cell::RefCell::new(None)};}
#[cfg(test)]
pub(crate) static FILTER_JOBS: std::sync::Mutex<Vec<bool>> = std::sync::Mutex::new(Vec::new());
#[cfg(test)]
thread_local! {
    pub(crate) static WORKSPACE_GATE:std::cell::RefCell<Option<tokio::sync::oneshot::Receiver<()>>>=const {std::cell::RefCell::new(None)};
    pub(crate) static WORKSPACE_ARRIVED:std::cell::Cell<bool>=const {std::cell::Cell::new(false)};
    pub(crate) static WORKSPACE_APPLIED:std::cell::RefCell<Vec<String>>=const {std::cell::RefCell::new(Vec::new())};
}

impl Foundation {
    pub fn arrange_symbols_scene(
        &mut self,
        step: crate::state::scenes::Step,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use crate::state::scenes::Step;
        use gpui::EntityInputHandler;
        match step {
            Step::Targets => {
                let Some(doc) = self
                    .documents
                    .active()
                    .filter(|doc| doc.name() == "backends.ts")
                else {
                    return false;
                };
                let Some(byte) = doc
                    .buffer
                    .as_ref()
                    .and_then(|buffer| buffer.to_string().find("interface SessionBackend"))
                else {
                    return false;
                };
                self.select_at(byte + "interface ".len(), false, false, cx);
                self.go_to_implementation(cx)
            }
            Step::WorkspaceSymbols => {
                if !self.open_workspace_symbols(window, cx) {
                    return false;
                }
                self.replace_text_in_range(None, "sess", window, cx);
                true
            }
            Step::FileStructure | Step::FileStructureQuery => {
                if !self.open_file_structure(window, cx) {
                    return false;
                }
                if step == Step::FileStructureQuery {
                    self.replace_text_in_range(None, "ret", window, cx);
                }
                true
            }
            _ => false,
        }
    }

    pub fn arrange_symbols_scene_ready(&self, step: crate::state::scenes::Step) -> bool {
        use crate::state::scenes::Step;
        let Some(popup) = &self.popup else {
            return false;
        };
        let Some(symbols) = &popup.symbols else {
            return false;
        };
        let (kind, query) = match step {
            Step::Targets => (SymbolList::Targets, ""),
            Step::WorkspaceSymbols => (SymbolList::Workspace, "sess"),
            Step::FileStructure => (SymbolList::Structure, ""),
            Step::FileStructureQuery => (SymbolList::Structure, "ret"),
            _ => return false,
        };
        symbols.kind == kind
            && symbols.status == Status::Ready
            && !symbols.request_running
            && !symbols.filter_running
            && !symbols.rows.is_empty()
            && popup.state.query() == query
            && symbols
                .ticket
                .as_ref()
                .is_some_and(|ticket| symbols.slot.accepts(ticket, &self.symbol_current(kind)))
            && (kind != SymbolList::Structure || symbols.filter_query.as_deref() == Some(query))
    }
}
