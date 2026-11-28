use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        call_hierarchy::{Message, Mode, Row, Session},
        dock::{TOOL_WINDOWS, ToolWindowId},
        documents::DocumentId,
        lsp::{Answer, CallDirection, Command, Query},
        virtual_tree::Key,
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};
use serde_json::Value;
use std::{collections::HashMap, ops::Range, sync::Arc};
use tempest_lsp::rpc::Error;
use tempest_project::DocumentKey;

const WINDOW: ToolWindowId = ToolWindowId::CallHierarchy;
const STALE: &str = "Call hierarchy is out of date; press ⌃⌥H again";

#[derive(Default)]
pub(crate) struct CallHierarchy {
    pub(crate) session: Option<Session>,
    pub(crate) pending: HashMap<u64, Task<()>>,
    generation: u64,
    next_request: u64,
    server: Option<(u64, u64)>,
    preparing: bool,
    message: Option<Message>,
    scroll: UniformListScrollHandle,
}

impl CallHierarchy {
    pub(crate) fn message_text(&self) -> String {
        if self.preparing {
            return "Preparing call hierarchy…".into();
        }
        self.message.as_ref().map_or_else(
            || {
                TOOL_WINDOWS
                    .iter()
                    .find(|spec| spec.id == WINDOW)
                    .unwrap()
                    .empty
                    .into()
            },
            Message::text,
        )
    }
}

struct Origin {
    document: DocumentId,
    key: DocumentKey,
}

enum Request {
    Prepare { origin: Origin, retried: bool },
    Calls { mode: Mode, node: Key },
}

pub(crate) fn register(
    element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    element
        .when(
            ActionId::CallHierarchyWindow.spec().enabled(context, true),
            |element| {
                element.on_action(cx.listener(
                    |this, _: &actions::CallHierarchyWindow, window, cx| {
                        this.toggle_tool_window(WINDOW, window, cx);
                    },
                ))
            },
        )
        .when(
            ActionId::ShowCallHierarchy.spec().enabled(context, true),
            |element| {
                element.on_action(cx.listener(
                    |this, _: &actions::ShowCallHierarchy, window, cx| {
                        this.show_call_hierarchy(window, cx);
                    },
                ))
            },
        )
}

impl Foundation {
    pub(crate) fn call_hierarchy_action_context(&self, context: &mut ActionContext) {
        context.can_call_hierarchy = context.editor_focused && self.documents.active.is_some();
    }

    pub(crate) fn show_call_hierarchy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_composition();
        self.flush_pending_command(cx);
        self.sync_language_server(cx);
        self.sync_call_hierarchy(cx);
        self.call_hierarchy.generation = self.call_hierarchy.generation.wrapping_add(1);
        self.call_hierarchy.session = None;
        self.call_hierarchy.preparing = false;
        self.call_hierarchy.message = None;
        self.call_hierarchy.scroll = UniformListScrollHandle::new();
        self.show_tool_window(WINDOW, window, cx);
        let Some(doc) = self.documents.active() else {
            return;
        };
        let Some(key) = doc.key().filter(|_| {
            crate::lsp::server_language(doc).is_some()
                && doc.mode.language_features_enabled()
                && doc.valid_utf8
        }) else {
            self.call_hierarchy.message = Some(Message::Unavailable);
            return;
        };
        let Some(connection) = self.lsp_status.connection.as_ref() else {
            self.call_hierarchy.message = Some(Message::NotRunning);
            return;
        };
        if !connection.capabilities.call_hierarchy || self.lsp_attached.get(&doc.id) != Some(key) {
            self.call_hierarchy.message = Some(Message::Unavailable);
            return;
        }
        let origin = Origin {
            document: doc.id,
            key: key.clone(),
        };
        self.call_hierarchy.server = self.call_hierarchy_server();
        self.prepare_call_hierarchy(origin, false, cx);
    }

    fn prepare_call_hierarchy(&mut self, origin: Origin, retried: bool, cx: &mut Context<Self>) {
        let Some(doc) = self
            .documents
            .get(origin.document)
            .filter(|doc| doc.key() == Some(&origin.key))
        else {
            self.call_hierarchy.preparing = false;
            self.call_hierarchy.message = Some(Message::Unavailable);
            return;
        };
        let byte = doc.selections.selections[0].head;
        let version = doc.version;
        self.call_hierarchy.preparing = true;
        self.request_call_hierarchy(
            Some(origin.key.clone()),
            version,
            Query::PrepareCallHierarchy { byte },
            Request::Prepare { origin, retried },
            cx,
        );
    }

    fn request_call_hierarchy(
        &mut self,
        key: Option<DocumentKey>,
        version: u64,
        query: Query,
        request: Request,
        cx: &mut Context<Self>,
    ) {
        let (Some(session), Some(server)) = (&self.lsp_session, self.call_hierarchy.server) else {
            return;
        };
        let (reply, incoming) = tokio::sync::oneshot::channel();
        session.send(Command::Request {
            key,
            generation: server.1,
            version,
            query,
            reply,
        });
        let host = &mut self.call_hierarchy;
        let generation = host.generation;
        let id = host.next_request;
        host.next_request = id.wrapping_add(1);
        host.pending.insert(
            id,
            cx.spawn(async move |this, cx| {
                let answer = incoming.await.unwrap_or(Err(Error::Closed));
                let _ = this.update(cx, |this, cx| {
                    this.call_hierarchy.pending.remove(&id);
                    if this.call_hierarchy.generation != generation {
                        return;
                    }
                    if this.call_hierarchy_server() != Some(server) {
                        return;
                    }
                    this.receive_call_hierarchy(request, answer, cx);
                    cx.notify();
                });
            }),
        );
    }

    fn receive_call_hierarchy(
        &mut self,
        request: Request,
        answer: Result<Answer, Error>,
        cx: &mut Context<Self>,
    ) {
        match request {
            Request::Prepare { origin, retried } => {
                self.call_hierarchy.preparing = false;
                match answer {
                    Ok(Answer::CallHierarchyItems { items, encoding }) if !items.is_empty() => {
                        self.call_hierarchy.session = Some(Session::new(
                            items,
                            encoding,
                            self.call_hierarchy.generation,
                        ));
                        self.set_call_hierarchy_mode(Mode::Callers, cx);
                    }
                    Ok(Answer::CallHierarchyItems { .. }) => {
                        self.call_hierarchy.message = Some(Message::NoSymbol);
                    }
                    Ok(Answer::Stale) if !retried => {
                        self.sync_language_server(cx);
                        self.prepare_call_hierarchy(origin, true, cx);
                    }
                    Ok(Answer::Stale) => {
                        self.call_hierarchy.message = Some(Message::Failed(
                            "the document changed again. Press ⌃⌥H to retry.".into(),
                        ));
                    }
                    answer => self.call_hierarchy.message = Some(request_failure(answer)),
                }
            }
            Request::Calls { mode, node } => {
                let Some(session) = self.call_hierarchy.session.as_mut() else {
                    return;
                };
                match answer {
                    Ok(Answer::CallHierarchyCalls {
                        calls, truncated, ..
                    }) => {
                        session.loaded(mode, &node, calls, truncated);
                    }
                    Ok(Answer::Stale) => session.failed(mode, &node, STALE.into()),
                    answer => session.failed(mode, &node, request_failure(answer).text()),
                }
            }
        }
    }

    fn request_calls(&mut self, mode: Mode, node: Key, item: Arc<Value>, cx: &mut Context<Self>) {
        let direction = match mode {
            Mode::Callers => CallDirection::Incoming,
            Mode::Callees => CallDirection::Outgoing,
        };
        self.request_call_hierarchy(
            None,
            0,
            Query::CallHierarchyCalls { item, direction },
            Request::Calls { mode, node },
            cx,
        );
    }

    fn set_call_hierarchy_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        let Some(session) = self.call_hierarchy.session.as_mut() else {
            return;
        };
        let changed = session.mode != mode;
        let requests = session.set_mode(mode);
        let tree = session.tree_mut();
        if tree.selected().is_none() {
            tree.move_selection(1);
        }
        if changed {
            self.scroll_call_hierarchy_selection();
        }
        for (node, item) in requests {
            self.request_calls(mode, node, item, cx);
        }
    }

    fn toggle_call_hierarchy_row(&mut self, key: &Key, cx: &mut Context<Self>) {
        if let Some(session) = self.call_hierarchy.session.as_mut() {
            let mode = session.mode;
            if let Some((node, item)) = session.toggle(key) {
                session.error = None;
                self.request_calls(mode, node, item, cx);
            }
        }
    }

    fn call_hierarchy_server(&self) -> Option<(u64, u64)> {
        self.lsp_status
            .connection
            .as_ref()
            .map(|connection| (self.lsp_epoch, connection.generation))
    }

    pub(crate) fn sync_call_hierarchy(&mut self, cx: &mut Context<Self>) {
        if self.call_hierarchy.server.is_some()
            && self.call_hierarchy.server != self.call_hierarchy_server()
        {
            let host = &mut self.call_hierarchy;
            host.server = None;
            host.pending.clear();
            host.session = None;
            host.preparing = false;
            host.message = None;
            cx.notify();
        }
    }

    pub(crate) fn call_hierarchy_key(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.tool_window_focused(WINDOW) || event.keystroke.modifiers != Modifiers::default() {
            return false;
        }
        let Some(session) = self.call_hierarchy.session.as_mut() else {
            return false;
        };
        let tree = session.tree_mut();
        let key = event.keystroke.key.as_str();
        match key {
            "up" | "down" => {
                let prior = tree.selected().cloned();
                tree.move_selection(if key == "up" { -1 } else { 1 });
                if tree
                    .selected()
                    .and_then(|key| tree.get(key))
                    .is_some_and(|row| row.item.is_none())
                {
                    tree.select(prior);
                }
                self.scroll_call_hierarchy_selection();
            }
            "left" | "right" => {
                if let Some(selected) = tree.selected().cloned()
                    && tree.expanded().contains(&selected) == (key == "left")
                {
                    self.toggle_call_hierarchy_row(&selected, cx);
                }
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    fn scroll_call_hierarchy_selection(&self) {
        if let Some(session) = &self.call_hierarchy.session {
            let tree = session.tree();
            if let Some(index) = tree
                .rows()
                .iter()
                .position(|row| Some(&row.key) == tree.selected())
            {
                self.call_hierarchy
                    .scroll
                    .scroll_to_item(index, ScrollStrategy::Nearest);
            }
        }
    }

    pub(crate) fn call_hierarchy_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let c = &a.theme.color;
        let s = &a.scales;
        let view = div()
            .id("call-hierarchy")
            .debug_selector(|| "call-hierarchy".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h(length(s.space.step_0));
        let Some(session) = self.call_hierarchy.session.as_ref() else {
            return view
                .items_center()
                .justify_center()
                .text_color(color(c.text_muted))
                .child(
                    div()
                        .debug_selector(|| "call-hierarchy-message".into())
                        .child(self.call_hierarchy.message_text()),
                )
                .into_any_element();
        };
        view.child(self.call_hierarchy_header(session, a, cx))
            .child(
                uniform_list(
                    "call-hierarchy-list",
                    session.tree().len(),
                    cx.processor(|this, range: Range<usize>, _, cx| {
                        range
                            .map(|index| this.call_hierarchy_row(index, cx))
                            .collect()
                    }),
                )
                .debug_selector(|| "call-hierarchy-list".into())
                .flex_1()
                .min_h(length(s.space.step_0))
                .w_full()
                .track_scroll(&self.call_hierarchy.scroll),
            )
            .into_any_element()
    }

    fn call_hierarchy_header(
        &self,
        session: &Session,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Div {
        let c = &a.theme.color;
        let s = &a.scales;
        let button = |mode, id: &'static str, label| {
            let selected = session.mode == mode;
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex()
                .items_center()
                .flex_shrink_0()
                .h(length(s.metric.toolbar_button_height))
                .px(length(s.space.step_2))
                .rounded(length(s.radius.sm))
                .cursor_pointer()
                .when(selected, |el| {
                    el.bg(color(c.fill_active))
                        .text_color(color(c.text_primary))
                })
                .when(!selected, |el| {
                    el.text_color(color(c.text_muted))
                        .hover(|el| el.bg(color(c.fill_hover)))
                })
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus_tool_window(WINDOW, window, cx);
                    this.set_call_hierarchy_mode(mode, cx);
                    cx.notify();
                }))
        };
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(length(s.space.step_1))
            .px(length(s.metric.dock_tab_padding_x))
            .child(button(Mode::Callers, "call-hierarchy-callers", "Callers"))
            .child(button(Mode::Callees, "call-hierarchy-callees", "Callees"))
            .children(session.error.as_ref().map(|error| {
                div()
                    .debug_selector(|| "call-hierarchy-error".into())
                    .min_w(length(s.space.step_0))
                    .truncate()
                    .text_color(color(c.diag_error))
                    .child(error.clone())
            }))
    }

    fn call_hierarchy_row(&self, index: usize, cx: &Context<Self>) -> Stateful<Div> {
        #[cfg(test)]
        ROWS_RENDERED.set(ROWS_RENDERED.get() + 1);
        let a = cx.global::<ThemeAdapter>();
        let c = &a.theme.color;
        let s = &a.scales;
        let session = self.call_hierarchy.session.as_ref().unwrap();
        let tree = session.tree();
        let visible = &tree.rows()[index];
        let key = visible.key.clone();
        let Row {
            item, recursive, ..
        } = tree.get(&key).unwrap();
        let selected = tree.selected() == Some(&key);
        let row = div()
            .id(("call-hierarchy-row", index))
            .debug_selector(move || {
                if selected {
                    format!("call-hierarchy-selected-row-{index}")
                } else {
                    format!("call-hierarchy-row-{index}")
                }
            })
            .flex()
            .items_center()
            .h(length(s.metric.tree_row_height))
            .w_full()
            .pl(length(
                s.metric.dock_tab_padding_x + visible.depth as f32 * s.metric.tree_indent,
            ))
            .pr(length(s.metric.dock_tab_padding_x))
            .gap(length(s.space.step_2));
        let Some(item) = item else {
            return row
                .text_color(color(c.text_muted))
                .child(format!("First {} calls", crate::state::lsp::CALL_LIMIT));
        };
        let stamp = (session.generation, session.mode);
        let disclosure = div()
            .flex()
            .h_full()
            .w(length(s.metric.tree_chevron_box))
            .items_center()
            .justify_center()
            .flex_shrink_0();
        let path = item.key.path();
        let relative_path = self
            .canonical_file_operation_root
            .as_ref()
            .and_then(|root| path.strip_prefix(root).ok())
            .unwrap_or(path)
            .display()
            .to_string();
        row.when(selected, |el| el.bg(color(c.fill_selected)))
            .when(!selected, |el| el.hover(|el| el.bg(color(c.fill_hover))))
            .child(if visible.expandable {
                let toggle = key.clone();
                disclosure
                    .id(("call-hierarchy-disclosure", index))
                    .debug_selector(move || format!("call-hierarchy-disclosure-{index}"))
                    .cursor_pointer()
                    .child(
                        svg()
                            .path(if visible.expanded {
                                "icons/chevron-down.svg"
                            } else {
                                "icons/chevron-right.svg"
                            })
                            .size(length(s.metric.icon_sm))
                            .text_color(color(c.text_secondary)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.select_call_hierarchy_row(stamp, &toggle, window, cx) {
                            this.toggle_call_hierarchy_row(&toggle, cx);
                        }
                        cx.stop_propagation();
                    }))
                    .into_any_element()
            } else {
                disclosure.into_any_element()
            })
            .child(
                div()
                    .min_w(length(s.space.step_0))
                    .truncate()
                    .when(item.deprecated, |el| el.text_color(color(c.text_muted)))
                    .child(crate::state::label::single_line(&item.name)),
            )
            .child(
                div()
                    .debug_selector({
                        let path = relative_path.clone();
                        move || format!("call-hierarchy-path-{path}")
                    })
                    .min_w(length(s.space.step_0))
                    .truncate()
                    .text_color(color(c.text_muted))
                    .child(relative_path),
            )
            .when(*recursive, |el| {
                el.child(
                    div()
                        .debug_selector(move || format!("call-hierarchy-recursive-{index}"))
                        .flex_shrink_0()
                        .text_color(color(c.text_muted))
                        .child("recursive call"),
                )
            })
            .when(visible.loading, |el| {
                el.child(
                    div()
                        .flex_shrink_0()
                        .text_color(color(c.text_muted))
                        .child("Loading…"),
                )
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select_call_hierarchy_row(stamp, &key, window, cx);
            }))
    }

    fn select_call_hierarchy_row(
        &mut self,
        stamp: (u64, Mode),
        key: &Key,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(session) = self
            .call_hierarchy
            .session
            .as_mut()
            .filter(|s| (s.generation, s.mode) == stamp)
        else {
            return false;
        };
        session.tree_mut().select(Some(key.clone()));
        self.focus_tool_window(WINDOW, window, cx);
        true
    }
}

fn request_failure(answer: Result<Answer, Error>) -> Message {
    match answer {
        Err(Error::Unsupported) => Message::Unavailable,
        Err(Error::Remote(error)) if error.code == -32601 => Message::Unavailable,
        Err(Error::Remote(error)) => Message::Failed(error.message),
        Err(Error::Protocol(error) | Error::Transport(error)) => Message::Failed(error),
        Err(Error::Closed) => Message::Failed("Language server connection closed".into()),
        Ok(_) => Message::Failed("Unexpected language server response".into()),
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static ROWS_RENDERED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
