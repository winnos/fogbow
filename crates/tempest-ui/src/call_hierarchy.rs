use crate::{
    actions, code_preview,
    find_preview::{Unavailable, read_source},
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        call_hierarchy::{Message, Mode, Row, Session, Versions},
        dock::{TOOL_WINDOWS, ToolWindowId},
        documents::DocumentId,
        lsp::{Answer, CallDirection, Command, DefinitionTarget, Query},
        virtual_tree::Key,
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};
use serde_json::Value;
use std::{collections::HashMap, ops::Range, sync::Arc};
use tempest_lsp::{lifecycle::Encoding, rpc::Error, sync};
use tempest_project::DocumentKey;
use tempest_text::Buffer;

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
    waiting: Option<Origin>,
    message: Option<Message>,
    pub(crate) scroll: UniformListScrollHandle,
    pub(crate) preview: Preview,
    measuring: bool,
}

#[derive(Default)]
pub(crate) struct Preview {
    split: bool,
    pub(crate) target: Option<PreviewTarget>,
    pub(crate) source: Option<Result<PreviewSource, Unavailable>>,
    pub(crate) pending: Option<Task<()>>,
    scroll: UniformListScrollHandle,
    #[cfg(test)]
    pub(crate) reads: Arc<std::sync::Mutex<Vec<(std::path::PathBuf, bool)>>>,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct PreviewTarget {
    stamp: (u64, Mode),
    pub(crate) node: Key,
    file: DocumentKey,
    open: Option<(DocumentId, u64)>,
    stale: bool,
}

pub(crate) struct PreviewSource {
    pub(crate) buffer: Buffer,
    pub(crate) ranges: Vec<Range<usize>>,
    pub(crate) lines: Range<usize>,
    pub(crate) current_line: usize,
    primary: usize,
    max_ends: Vec<usize>,
}

impl PreviewSource {
    pub(crate) fn new(buffer: Buffer, mut ranges: Vec<Range<usize>>, context: usize) -> Self {
        let primary_start = ranges.first().map_or(0, |range| range.start);
        let current_line = buffer.byte_to_line(primary_start);
        ranges.sort_by_key(|range| range.start);
        let primary = ranges.partition_point(|range| range.start < primary_start);
        let max_ends: Vec<_> = ranges
            .iter()
            .scan(0usize, |max_end, range| {
                *max_end = (*max_end).max(range.end);
                Some(*max_end)
            })
            .collect();
        let first = ranges.first().map_or(0, |range| range.start);
        let last = max_ends.last().copied().unwrap_or(0);
        let lines = buffer.byte_to_line(first).saturating_sub(context)
            ..(buffer.byte_to_line(last) + context + 1).min(buffer.line_count());
        Self {
            buffer,
            ranges,
            lines,
            current_line,
            primary,
            max_ends,
        }
    }

    fn column(&self, start: usize, end: usize) -> usize {
        let first = self.ranges.partition_point(|range| range.start < start);
        let primary = self
            .ranges
            .get(self.primary)
            .filter(|range| (start..end).contains(&range.start));
        primary
            .or_else(|| self.ranges.get(first).filter(|range| range.start < end))
            .map_or(0, |range| range.start - start)
    }

    pub(crate) fn marks(&self, line: &code_preview::Line) -> code_preview::Marks {
        let end = self
            .ranges
            .partition_point(|range| range.start <= line.range.end);
        // A range starting on a previous line can still cross into this one.
        let start = self.max_ends[..end].partition_point(|end| *end < line.range.start);
        code_preview::Marks {
            highlights: self.ranges[start..end]
                .iter()
                .enumerate()
                .filter_map(|(index, range)| {
                    #[cfg(test)]
                    MARK_RANGES_VISITED.set(MARK_RANGES_VISITED.get() + 1);
                    Some((line.display(range)?, start + index == self.primary))
                })
                .collect(),
            runs: None,
            change: None,
        }
    }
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

    pub(crate) fn awaiting_invocation(&self) -> bool {
        !self.preparing && self.session.is_none() && self.message.is_none()
    }

    pub(crate) fn has_no_symbol(&self) -> bool {
        matches!(self.message, Some(Message::NoSymbol))
    }

    pub(crate) fn preview_ready(&self, session: &Session, key: &Key) -> bool {
        self.preview.source.is_some()
            && self.preview.target.as_ref().is_some_and(|target| {
                target.stamp == (session.generation, session.mode) && &target.node == key
            })
    }
}

struct Origin {
    document: DocumentId,
    key: DocumentKey,
}

enum Request {
    Prepare {
        origin: Origin,
        version: u64,
        retried: bool,
    },
    Calls {
        mode: Mode,
        node: Key,
    },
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
        self.sync_call_hierarchy_server(cx);
        self.call_hierarchy.generation = self.call_hierarchy.generation.wrapping_add(1);
        self.call_hierarchy.session = None;
        self.call_hierarchy.preparing = false;
        self.call_hierarchy.waiting = None;
        self.call_hierarchy.message = None;
        self.call_hierarchy.scroll = UniformListScrollHandle::new();
        self.call_hierarchy.preview = Preview::default();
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
        let origin = Origin {
            document: doc.id,
            key: key.clone(),
        };
        if self.call_hierarchy_server().is_none() && self.call_hierarchy_server_starting() {
            self.call_hierarchy.waiting = Some(origin);
            self.call_hierarchy.message = Some(Message::Waiting);
            return;
        }
        self.start_call_hierarchy(origin, cx);
    }

    fn start_call_hierarchy(&mut self, origin: Origin, cx: &mut Context<Self>) {
        let Some(connection) = self.lsp_status.connection.as_ref() else {
            self.call_hierarchy.message = Some(Message::NotRunning);
            return;
        };
        if !connection.capabilities.call_hierarchy
            || self.lsp_attached.get(&origin.document) != Some(&origin.key)
        {
            self.call_hierarchy.message = Some(Message::Unavailable);
            return;
        }
        self.call_hierarchy.message = None;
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
            Request::Prepare {
                origin,
                version,
                retried,
            },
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
        let versions = self
            .documents
            .tabs
            .iter()
            .filter(|doc| doc.view.is_none() && doc.buffer.is_some())
            .filter_map(|doc| Some((doc.key()?.clone(), doc.version)))
            .collect();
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
                    this.receive_call_hierarchy(request, answer, versions, cx);
                    cx.notify();
                });
            }),
        );
    }

    fn receive_call_hierarchy(
        &mut self,
        request: Request,
        answer: Result<Answer, Error>,
        versions: Versions,
        cx: &mut Context<Self>,
    ) {
        match request {
            Request::Prepare {
                origin,
                version,
                retried,
            } => {
                self.call_hierarchy.preparing = false;
                let answer = match answer {
                    Ok(Answer::CallHierarchyItems { .. })
                        if self.documents.get(origin.document).is_none_or(|doc| {
                            doc.key() != Some(&origin.key) || doc.version != version
                        }) =>
                    {
                        Ok(Answer::Stale)
                    }
                    answer => answer,
                };
                match answer {
                    Ok(Answer::CallHierarchyItems { items, encoding }) if !items.is_empty() => {
                        let mut session =
                            Session::new(items, encoding, self.call_hierarchy.generation);
                        session.root_versions = versions;
                        self.call_hierarchy.session = Some(session);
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
                        session.loaded_with_versions(mode, &node, calls, truncated, &versions);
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

    pub(crate) fn set_call_hierarchy_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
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
                session.set_error(None);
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

    pub(crate) fn sync_call_hierarchy(&mut self, width: Pixels, cx: &mut Context<Self>) {
        self.sync_call_hierarchy_server(cx);
        if (self.call_hierarchy_server().is_some() || !self.call_hierarchy_server_starting())
            && let Some(origin) = self.call_hierarchy.waiting.take()
        {
            self.start_call_hierarchy(origin, cx);
        }
        self.sync_call_hierarchy_preview(width, cx);
    }

    fn call_hierarchy_server_starting(&self) -> bool {
        matches!(
            self.lsp_status.state,
            Some(tempest_lsp::lifecycle::State::Starting)
        )
    }

    fn sync_call_hierarchy_server(&mut self, cx: &mut Context<Self>) {
        if self.call_hierarchy.server.is_some()
            && self.call_hierarchy.server != self.call_hierarchy_server()
        {
            let host = &mut self.call_hierarchy;
            host.server = None;
            host.pending.clear();
            host.session = None;
            host.preparing = false;
            host.message = None;
            host.preview = Preview::default();
            cx.notify();
        }
    }

    pub(crate) fn call_hierarchy_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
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
            "enter" => self.navigate_call_hierarchy_selection(window, cx),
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
        let split = self.call_hierarchy.preview.split;
        let tree = uniform_list(
            "call-hierarchy-list",
            session.tree().len(),
            cx.processor(|this, range: Range<usize>, _, cx| {
                range
                    .map(|index| this.call_hierarchy_row(index, cx))
                    .collect()
            }),
        )
        .debug_selector(|| "call-hierarchy-list".into())
        .min_h(length(s.space.step_0))
        .when(split, |el| {
            el.flex_none().w(length(s.metric.find_window_tree_width))
        })
        .when(!split, |el| el.flex_1().w_full())
        .track_scroll(&self.call_hierarchy.scroll);
        view.child(self.call_hierarchy_header(session, a, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(length(s.space.step_0))
                    .overflow_hidden()
                    .child(tree)
                    .when(split, |el| {
                        el.child(self.call_hierarchy_preview_view(a, cx))
                    })
                    .when(
                        self.call_hierarchy.measuring && session.mode == Mode::Callers,
                        |el| {
                            el.relative().child(self.perf_call_hierarchy_paint(
                                session.generation,
                                session.tree().len().saturating_sub(1),
                            ))
                        },
                    ),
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
            .children(session.error().map(|error| {
                div()
                    .debug_selector(|| "call-hierarchy-error".into())
                    .min_w(length(s.space.step_0))
                    .truncate()
                    .text_color(color(c.diag_error))
                    .child(error.to_owned())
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
        let relative_path = self.call_hierarchy_path(&item.key);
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
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if this.select_call_hierarchy_row(stamp, &key, window, cx)
                    && event.click_count() >= 2
                {
                    this.navigate_call_hierarchy_selection(window, cx);
                }
            }))
    }

    pub(crate) fn select_call_hierarchy_row(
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

impl Foundation {
    fn navigate_call_hierarchy_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(server) = self.call_hierarchy.server else {
            return;
        };
        if self.call_hierarchy_server() != Some(server) {
            return;
        }
        let Some(session) = &self.call_hierarchy.session else {
            return;
        };
        let Some((key, position, version)) = session
            .tree()
            .selected()
            .and_then(|key| session.target(key))
        else {
            return;
        };
        if self
            .call_hierarchy_document(&key)
            .map_or(0, |(_, version)| version)
            != version
        {
            self.call_hierarchy
                .session
                .as_mut()
                .unwrap()
                .set_error(Some(STALE.into()));
            cx.notify();
            return;
        }
        let target = DefinitionTarget {
            key,
            position,
            encoding: session.encoding,
        };
        self.focus_editor(window, cx);
        let request = self.navigation.checkpoint(&self.documents, server.1);
        self.navigate_symbol_target(request, target, cx);
    }

    fn call_hierarchy_path(&self, key: &DocumentKey) -> String {
        let path = key.path();
        self.canonical_file_operation_root
            .as_ref()
            .and_then(|root| path.strip_prefix(root).ok())
            .unwrap_or(path)
            .display()
            .to_string()
    }

    fn call_hierarchy_preview_target(&self) -> Option<PreviewTarget> {
        let session = self.call_hierarchy.session.as_ref()?;
        let node = session.tree().selected()?;
        let (file, version) = session.preview_location(node)?;
        let open = self.call_hierarchy_document(file);
        Some(PreviewTarget {
            stamp: (session.generation, session.mode),
            node: node.clone(),
            file: file.clone(),
            open,
            stale: open.map_or(0, |(_, version)| version) != version,
        })
    }

    fn call_hierarchy_document(&self, file: &DocumentKey) -> Option<(DocumentId, u64)> {
        self.documents
            .tabs
            .iter()
            .find(|doc| doc.key() == Some(file) && doc.view.is_none() && doc.buffer.is_some())
            .map(|doc| (doc.id, doc.version))
    }

    pub(crate) fn sync_call_hierarchy_preview(&mut self, width: Pixels, cx: &mut Context<Self>) {
        let a = cx.global::<ThemeAdapter>();
        let metric = &a.scales.metric;
        let split = self.dock.showing(WINDOW)
            && self.tool_window_width(WINDOW, width, a)
                >= length(metric.find_window_tree_width + metric.find_window_preview_min_width);
        let selected = split
            .then(|| self.call_hierarchy_preview_target())
            .flatten();
        let preview = &mut self.call_hierarchy.preview;
        preview.split = split;
        if preview.target == selected {
            return;
        }
        preview.pending = None;
        let prior_target = preview.target.take();
        let prior_source = preview.source.take();
        let Some(target) = selected else {
            return;
        };
        preview.target = Some(target.clone());
        if target.stale {
            return;
        }
        let session = self.call_hierarchy.session.as_ref().unwrap();
        let ranges = session.preview(&target.node).unwrap().ranges;
        let encoding = session.encoding;
        let path = target.file.path().to_owned();
        let snapshot = target
            .open
            .and_then(|(id, _)| self.documents.get(id)?.buffer.as_ref())
            .map(Buffer::snapshot);
        let buffer = if prior_target
            .is_some_and(|prior| prior.file == target.file && prior.open == target.open)
            && let Some(Ok(source)) = prior_source
        {
            Some(source.buffer)
        } else {
            snapshot
        };
        if let Some(buffer) = buffer {
            self.adopt_call_hierarchy_preview(Ok(buffer), ranges, encoding, cx);
            return;
        }

        let root = self
            .canonical_file_operation_root
            .clone()
            .unwrap_or_default();
        #[cfg(test)]
        let reads = Arc::clone(&preview.reads);
        preview.pending = Some(cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            let loaded = executor
                .clone()
                .spawn(async move {
                    #[cfg(test)]
                    reads
                        .lock()
                        .unwrap()
                        .push((path.clone(), executor.is_main_thread()));
                    read_source(&root, &path, None, true)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let preview = &this.call_hierarchy.preview;
                if this.dock.showing(WINDOW)
                    && this.call_hierarchy.server == this.call_hierarchy_server()
                    && preview.target.as_ref() == Some(&target)
                    && this.call_hierarchy_preview_target().as_ref() == Some(&target)
                {
                    this.adopt_call_hierarchy_preview(loaded, ranges, encoding, cx);
                    cx.notify();
                }
            });
        }));
    }

    fn adopt_call_hierarchy_preview(
        &mut self,
        loaded: Result<Buffer, Unavailable>,
        ranges: Vec<sync::Range>,
        encoding: Encoding,
        cx: &App,
    ) {
        let context = cx
            .global::<ThemeAdapter>()
            .scales
            .metric
            .find_window_preview_context_rows as usize;
        let preview = &mut self.call_hierarchy.preview;
        preview.pending = None;
        preview.scroll = UniformListScrollHandle::new();
        preview.source = Some(loaded.map(|buffer| {
            let ranges: Vec<_> = ranges
                .into_iter()
                .map(|range| {
                    let start = encoding.byte(&buffer, range.start);
                    let end = encoding.byte(&buffer, range.end).max(start);
                    start..end
                })
                .collect();
            PreviewSource::new(buffer, ranges, context)
        }));
        if let Some(Ok(source)) = preview.source.as_ref() {
            preview.scroll.scroll_to_item_strict(
                source.current_line - source.lines.start,
                ScrollStrategy::Center,
            );
        }
    }

    fn call_hierarchy_preview_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let c = &a.theme.color;
        let s = &a.scales;
        let preview = &self.call_hierarchy.preview;
        let pane = div()
            .id("call-hierarchy-preview")
            .debug_selector(|| "call-hierarchy-preview".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_w(length(s.space.step_0))
            .min_h(length(s.space.step_0))
            .overflow_hidden()
            .bg(color(c.surface_editor))
            .border_l(length(s.border.hairline))
            .border_color(color(c.border_subtle))
            .children(preview.target.as_ref().map(|target| {
                let path = self.call_hierarchy_path(&target.file);
                div()
                    .debug_selector({
                        let path = path.clone();
                        move || format!("call-hierarchy-preview-path-{path}")
                    })
                    .flex_shrink_0()
                    .truncate()
                    .px(length(s.space.step_2))
                    .py(length(s.space.step_1))
                    .text_color(color(c.text_muted))
                    .text_size(length(s.typography.ui_sm.size))
                    .child(path)
            }));
        let (label, selector) = match &preview.source {
            None if preview.target.as_ref().is_some_and(|target| target.stale) => {
                (STALE, "call-hierarchy-preview-stale")
            }
            None if preview.target.is_some() => {
                ("Loading preview…", "call-hierarchy-preview-loading")
            }
            None => (
                "Select a call to preview its source",
                "call-hierarchy-preview-empty",
            ),
            Some(Err(_)) => ("Preview unavailable", "call-hierarchy-preview-unavailable"),
            Some(Ok(source)) => {
                return pane.child(
                    uniform_list(
                        "call-hierarchy-preview-lines",
                        source.lines.len(),
                        cx.processor(|view, rows: Range<usize>, window, cx| {
                            let preview = &view.call_hierarchy.preview;
                            let (Some(target), Some(Ok(source))) =
                                (&preview.target, &preview.source)
                            else {
                                return Vec::new();
                            };
                            let a = cx.global::<ThemeAdapter>();
                            let s = &a.scales;
                            let code = &s.typography.code_md;
                            let width = f32::from(view.tool_window_width(
                                WINDOW,
                                window.viewport_size().width,
                                a,
                            )) - s.metric.find_window_tree_width;
                            let digits = source.lines.end.ilog10() as usize + 1;
                            let inset = 3. * s.space.step_2 + digits as f32 * code.size;
                            let columns = ((width - inset) / code.size).max(1.) as usize;
                            let tab_width = target
                                .open
                                .and_then(|(id, _)| view.documents.get(id))
                                .map_or(view.settings.tab_size as usize, |doc| {
                                    doc.indentation(&view.settings).tab_width
                                });
                            rows.map(|row| {
                                let line = source.lines.start + row;
                                let start = source.buffer.line_to_byte(line);
                                let end = source.buffer.line_to_byte(line + 1);
                                let column = source.column(start, end);
                                let style = code_preview::Style {
                                    a,
                                    line_height: length(code.line),
                                    tab_width,
                                    skip: if column >= columns {
                                        column - columns / 3
                                    } else {
                                        0
                                    },
                                    bytes: columns * char::MAX.len_utf8(),
                                };
                                let slice = code_preview::line(&source.buffer, line, &style);
                                let marks = source.marks(&slice);
                                code_preview::row(
                                    ("call-hierarchy-preview-line", line).into(),
                                    format!("call-hierarchy-preview-line-{line}"),
                                    Some((line + 1, digits)),
                                    slice,
                                    marks,
                                    &style,
                                )
                            })
                            .collect()
                        }),
                    )
                    .flex_1()
                    .min_h(length(s.space.step_0))
                    .w_full()
                    .track_scroll(&preview.scroll),
                );
            }
        };
        pane.child(
            div()
                .debug_selector(move || selector.into())
                .px(length(s.space.step_2))
                .py(length(s.space.step_1))
                .text_color(color(c.text_muted))
                .child(label),
        )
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
    pub(crate) static MARK_RANGES_VISITED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl CallHierarchy {
    pub(crate) fn begin_measurement(&mut self) -> u64 {
        let generation = self.generation.wrapping_add(1);
        *self = Self {
            generation,
            measuring: true,
            ..Self::default()
        };
        generation
    }
}
