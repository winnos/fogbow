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
    pub(crate) fn symbol_current(&self, kind: SymbolList) -> Current {
        if kind == SymbolList::Targets {
            return self.symbol_target_current();
        }
        let doc = self.documents.active();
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
        let current = self.symbol_current(kind);
        if let Some(ticket) = &symbols.ticket {
            if ticket.document != current.document {
                self.close_popup(window, cx);
                return;
            }
            if ticket.session != current.session || Some(ticket.generation) != current.generation {
                self.stop_symbols(cx);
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
            && symbols.kind != SymbolList::Targets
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
}
#[cfg(test)]
thread_local! {pub(crate) static FILTER_GATE: std::cell::RefCell<Option<tokio::sync::oneshot::Receiver<()>>> = const {std::cell::RefCell::new(None)};}
#[cfg(test)]
pub(crate) static FILTER_JOBS: std::sync::Mutex<Vec<bool>> = std::sync::Mutex::new(Vec::new());
