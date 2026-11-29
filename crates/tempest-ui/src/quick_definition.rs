use crate::{
    actions,
    anchored::AnchoredLayer,
    code_preview::{self, Marks, Style},
    document_view::read_document,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        anchored::{Side, room},
        file_policy::FILE_THRESHOLDS,
        lsp::{Answer, Command, Query},
        navigation::Navigation,
        quick_definition::{Loaded, Scroll, Session, Status},
        symbols::relative_line,
    },
    theme_adapter::{ThemeAdapter, color, length, shadow},
};
use gpui::{
    Context, Div, IntoElement, KeyDownEvent, ScrollStrategy, Stateful, Subscription, Task,
    UniformListScrollHandle, Window, div, prelude::*, uniform_list,
};
#[cfg(test)]
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::{cell::Cell, collections::HashMap, ops::Range, path::Path};
use tempest_syntax::language_for_path;

pub(crate) struct Popup {
    pub(crate) session: Session,
    navigation: Navigation,
    anchor: usize,
    generation: Option<u64>,
    task: Option<Task<()>>,
    _shortcuts: Subscription,
    layouts: HashMap<usize, ExcerptLayout>,
    pub(crate) scroll: UniformListScrollHandle,
    pub(crate) visible_rows: Cell<usize>,
    pub(crate) line_height: Cell<f32>,
    #[cfg(test)]
    pub(crate) built_rows: Cell<usize>,
    #[cfg(test)]
    pub(crate) max_shaped_bytes: Cell<usize>,
    #[cfg(test)]
    pub(crate) read_on_background: bool,
    #[cfg(test)]
    pub(crate) disk_reads: Arc<AtomicUsize>,
}

struct ExcerptLayout {
    tab_width: usize,
    columns: usize,
}

struct LoadedTarget {
    loaded: Loaded,
    layout: ExcerptLayout,
    #[cfg(test)]
    read_on_background: bool,
}

pub(crate) fn register(
    element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    element.when(
        ActionId::QuickDefinition.spec().enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|view, _: &actions::QuickDefinition, window, cx| {
                    view.show_quick_definition(window, cx);
                }),
            )
        },
    )
}

impl Foundation {
    pub(crate) fn show_quick_definition(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !ActionId::QuickDefinition
            .spec()
            .enabled(&self.action_context(), true)
        {
            return false;
        }
        self.flush_pending_command(cx);
        self.sync_language_server(cx);
        let Some(doc) = self.documents.active().filter(|doc| doc.buffer.is_some()) else {
            return false;
        };
        let anchor = doc.selections.selections[0].head;
        let version = doc.version;
        let key = self.lsp_attached.get(&doc.id).cloned();
        let generation = self
            .lsp_status
            .connection
            .as_ref()
            .map(|connection| connection.generation)
            .filter(|_| doc.mode.language_features_enabled() && key.is_some());
        // Marked text resets the caret and cancels ordinary navigation without
        // changing the committed document or selection that the peek uses.
        let mut navigation = Navigation::default();
        let origin = navigation.checkpoint(&self.documents, generation.unwrap_or_default());

        self.diagnostic_hover.hide();
        self.stop_hover_documentation();
        self.close_signature();
        self.close_completion();
        self.tooltips.hide_on_input();
        let owner_window = window.window_handle();
        // Workbench shortcuts such as Copy dispatch before raw key-down and
        // bypass the editor-command hook. Observe them after their handlers run.
        let shortcuts = cx.observe_keystrokes(move |view, event, window, cx| {
            if window.window_handle() == owner_window
                && view.composition().is_none()
                && let Some(action) = event.action.as_ref()
            {
                let action = action.as_any();
                if !action.is::<actions::QuickDefinition>()
                    && !action.is::<actions::MoveUp>()
                    && !action.is::<actions::MoveDown>()
                    && !action.is::<actions::MoveToLineStart>()
                    && !action.is::<actions::MoveToLineEnd>()
                    && !action.is::<actions::Indent>()
                    && !action.is::<actions::Outdent>()
                    && !action.is::<actions::InsertNewline>()
                {
                    view.close_quick_definition(cx);
                }
            }
        });
        let mut popup = Popup {
            session: Session::new(origin),
            navigation,
            anchor,
            generation,
            task: None,
            _shortcuts: shortcuts,
            layouts: HashMap::new(),
            scroll: UniformListScrollHandle::new(),
            visible_rows: Cell::new(0),
            line_height: Cell::new(0.),
            #[cfg(test)]
            built_rows: Cell::new(0),
            #[cfg(test)]
            max_shaped_bytes: Cell::new(0),
            #[cfg(test)]
            read_on_background: false,
            #[cfg(test)]
            disk_reads: Arc::default(),
        };

        if let (Some(generation), Some(key), Some(server)) = (generation, key, &self.lsp_session) {
            let (reply, incoming) = tokio::sync::oneshot::channel();
            server.send(Command::Request {
                key: Some(key),
                version,
                generation,
                query: Query::Definitions { byte: anchor },
                reply,
            });
            popup.task = Some(cx.spawn(async move |this, cx| {
                let targets = match incoming.await {
                    Ok(Ok(Answer::Definitions(targets))) => targets,
                    _ => Vec::new(),
                };
                let _ = this.update(cx, |view, cx| {
                    if !view.quick_definition_current() {
                        return;
                    }
                    let popup = view.quick_definition.as_mut().unwrap();
                    popup.session.set_definitions(targets);
                    popup.task = None;
                    view.load_shown_target(cx);
                    cx.notify();
                });
            }));
        } else {
            popup.session.set_targets(Vec::new());
        }
        self.quick_definition = Some(popup);
        cx.notify();
        true
    }

    pub(crate) fn load_shown_target(&mut self, cx: &mut Context<Self>) {
        let Some(popup) = &mut self.quick_definition else {
            return;
        };
        let (Some(index), Some(target)) = (popup.session.index(), popup.session.target().cloned())
        else {
            return;
        };
        let end = popup.session.target_end();
        let open = self.documents.tabs.iter().find_map(|doc| {
            if doc.key() != Some(&target.key) {
                return None;
            }
            Some((
                doc.buffer.as_ref()?.snapshot(),
                doc.syntax.tree(doc.version).cloned(),
                doc.mode.language_features_enabled() && doc.valid_utf8,
                doc.indentation(&self.settings).tab_width,
            ))
        });
        let root = self.canonical_file_operation_root.clone();
        let label = relative_line(&target, root.as_deref().unwrap_or_else(|| Path::new("")));
        let tab_width = self.settings.tab_size as usize;
        let executor = cx.background_executor();
        #[cfg(test)]
        let background = executor.clone();
        #[cfg(test)]
        let disk_reads = popup.disk_reads.clone();
        let load = executor.spawn(async move {
            let path = target.key.path();
            #[cfg(test)]
            let read_on_background = open.is_none() && !background.is_main_thread();
            let (buffer, tree, parse, tab_width) = match open {
                Some(snapshot) => snapshot,
                None => {
                    #[cfg(test)]
                    disk_reads.fetch_add(1, Ordering::Relaxed);
                    let (opened, config) = read_document(path.to_path_buf(), root).ok()?;
                    let parse = opened.disk.read_only_reason().is_none()
                        && FILE_THRESHOLDS
                            .mode(opened.size_bytes)
                            .language_features_enabled();
                    (
                        opened.buffer,
                        None,
                        parse,
                        config.tab_width.map_or(tab_width, |width| width as usize),
                    )
                }
            };
            let language = if parse { language_for_path(path) } else { None };
            let byte = target.encoding.byte(&buffer, target.position);
            let end = end.map_or(byte, |end| target.encoding.byte(&buffer, end).max(byte));
            let loaded = Loaded::new(buffer, tree.as_ref(), language, byte..end, label);
            let columns = excerpt_columns(&loaded, tab_width);
            Some(LoadedTarget {
                loaded,
                layout: ExcerptLayout { tab_width, columns },
                #[cfg(test)]
                read_on_background,
            })
        });

        popup.task = Some(cx.spawn(async move |this, cx| {
            let loaded = load.await;
            let _ = this.update(cx, |view, cx| {
                if !view.quick_definition_current() {
                    return;
                }
                let popup = view.quick_definition.as_mut().unwrap();
                if popup.session.index() != Some(index) {
                    return;
                }
                let loaded = loaded.map(|target| {
                    popup.layouts.insert(index, target.layout);
                    #[cfg(test)]
                    {
                        popup.read_on_background = target.read_on_background;
                    }
                    target.loaded
                });
                popup.session.complete_target(index, loaded);
                popup.task = None;
                cx.notify();
            });
        }));
    }

    fn quick_definition_current(&self) -> bool {
        self.quick_definition.as_ref().is_some_and(|popup| {
            self.editor_focused()
                && popup
                    .navigation
                    .origin_current(&popup.session.origin, &self.documents)
                && popup.generation.is_none_or(|generation| {
                    self.lsp_status
                        .connection
                        .as_ref()
                        .map(|connection| connection.generation)
                        == Some(generation)
                })
        })
    }

    fn close_quick_definition(&mut self, cx: &mut Context<Self>) {
        if self.quick_definition.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn sync_quick_definition(&mut self, cx: &mut Context<Self>) {
        if self.quick_definition.is_some() && !self.quick_definition_current() {
            self.close_quick_definition(cx);
        }
    }

    fn step_quick_definition(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.composition().is_some() || !self.quick_definition_current() {
            return;
        }
        let popup = self.quick_definition.as_mut().unwrap();
        if !popup.session.step(forward) {
            return;
        }
        popup.task = None;
        popup.visible_rows.set(0);
        popup.scroll = UniformListScrollHandle::new();
        if popup.session.status == Status::Loading {
            self.load_shown_target(cx);
        }
        cx.notify();
    }

    fn open_quick_definition(&mut self, cx: &mut Context<Self>) {
        if self.composition().is_some() || !self.quick_definition_current() {
            return;
        }
        let popup = self.quick_definition.as_ref().unwrap();
        if popup.session.status != Status::Ready {
            return;
        }
        let (Some(generation), Some(target)) = (popup.generation, popup.session.target().cloned())
        else {
            return;
        };
        // The peek's original document, version and selection were checked
        // above. Use the ordinary navigation checkpoint for the source jump.
        let request = self.navigation.checkpoint(&self.documents, generation);
        self.navigate_symbol_target(request, target, cx);
        self.close_quick_definition(cx);
    }

    fn scroll_quick_definition(&mut self, by: Scroll, cx: &mut Context<Self>) {
        let popup = self.quick_definition.as_mut().unwrap();
        let visible = popup.visible_rows.get();
        if visible == 0 {
            return;
        }
        let offset = -f32::from(popup.scroll.0.borrow().base_handle.offset().y);
        let top = (offset / popup.line_height.get()).round() as isize;
        popup.session.scroll(Scroll::Home, visible);
        popup.session.scroll(Scroll::Rows(top), visible);
        popup.session.scroll(by, visible);
        popup
            .scroll
            .scroll_to_item_strict(popup.session.top_row(visible), ScrollStrategy::Top);
        cx.notify();
    }

    pub(crate) fn quick_definition_action(
        &mut self,
        id: ActionId,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.quick_definition.is_none() || self.composition().is_some() {
            return false;
        }
        let by = match id {
            ActionId::MoveUp => Scroll::Rows(-1),
            ActionId::MoveDown => Scroll::Rows(1),
            ActionId::MoveToLineStart => Scroll::Home,
            ActionId::MoveToLineEnd => Scroll::End,
            ActionId::InsertNewline => {
                self.open_quick_definition(cx);
                return true;
            }
            ActionId::Indent | ActionId::Outdent => {
                self.step_quick_definition(id == ActionId::Indent, cx);
                return true;
            }
            _ => {
                self.close_quick_definition(cx);
                return id == ActionId::CollapseSelections;
            }
        };
        self.scroll_quick_definition(by, cx);
        true
    }

    pub(crate) fn quick_definition_key(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.quick_definition.is_none() || !self.editor_focused() || self.composition().is_some()
        {
            return false;
        }
        let key = &event.keystroke;
        let mods = key.modifiers;
        let by = match key.key.as_str() {
            "pageup" if !mods.modified() => Scroll::Pages(-1),
            "pagedown" if !mods.modified() => Scroll::Pages(1),
            // Read-only editors reach the raw listener for these bindings.
            "enter" if !mods.modified() => {
                self.open_quick_definition(cx);
                return true;
            }
            "tab" if !mods.alt && !mods.control && !mods.platform && !mods.function => {
                self.step_quick_definition(!mods.shift, cx);
                return true;
            }
            key => {
                self.close_quick_definition(cx);
                return key == "escape" && !mods.modified();
            }
        };
        self.scroll_quick_definition(by, cx);
        true
    }

    pub(crate) fn render_quick_definition(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnchoredLayer> {
        let popup = self.quick_definition.as_ref()?;
        let (anchor, area) = self.caret_anchor_rect(popup.anchor, window, cx)?;
        let s = &a.scales;
        let c = &a.theme.color;
        let gap = s.metric.anchored_gap;
        let margin = s.space.step_2;
        let border = s.border.hairline;
        let row_height = s.typography.code_md.line;
        let header_height = s.typography.ui_sm.line + s.space.step_2 * 2.;
        let max_height = room(anchor, area, Side::Above, gap, margin).max(room(
            anchor,
            area,
            Side::Below,
            gap,
            margin,
        ));
        let max_width = s
            .metric
            .quick_definition_width
            .min(area.width - margin * 2.);
        if max_width <= 0. || max_height <= 0. {
            return None;
        }
        let (selector, label) = match popup.session.status {
            Status::Loading => ("quick-definition-loading", "Loading definition…"),
            Status::Empty => ("quick-definition-empty", "No definition found"),
            Status::Unreadable => ("quick-definition-unreadable", "Could not read the file"),
            Status::Ready => (
                "quick-definition-header",
                popup.session.shown()?.label.as_str(),
            ),
        };
        let text = window.text_system();
        let code = &s.typography.code_md;
        let font = text.resolve_font(&a.font(true, code, false));
        let cell = text
            .layout_width(font, length(code.size), '0')
            .as_f32()
            .max(1.);
        let counter = popup.session.counter();
        let ready = popup.session.status == Status::Ready;
        let open_width = if ready {
            "Open".len() as f32 * cell + s.space.step_2 * 2. + s.space.step_1
        } else {
            0.
        };
        let control_width = open_width
            + counter.as_ref().map_or(0., |counter| {
                (counter.chars().count() + 2) as f32 * cell
                    + s.space.step_2 * 4.
                    + s.space.step_1 * 3.
            });
        let header_width =
            label.chars().count() as f32 * cell + s.space.step_3 * 2. + control_width;
        let mut width = max_width.min(header_width + border * 2.);
        let body = popup.session.shown().and_then(|loaded| {
            let visible = (((max_height - header_height - border * 2.) / row_height).floor()
                as usize)
                .min(s.metric.quick_definition_max_rows as usize)
                .min(loaded.peek.rows.len());
            let old_visible = popup.visible_rows.replace(visible);
            if visible == 0 {
                return None;
            }
            popup.line_height.set(row_height);
            if old_visible == 0 {
                popup
                    .scroll
                    .scroll_to_item_strict(popup.session.top_row(visible), ScrollStrategy::Top);
            }
            let digits = loaded.peek.rows.end.max(1).ilog10() as usize + 1;
            let inset = digits as f32 * cell + s.space.step_2 * 3. + border * 2.;
            let layout = popup.layouts.get(&popup.session.index()?)?;
            width = max_width.min(width.max(layout.columns as f32 * cell + inset));
            let columns = ((width - inset) / cell).max(1.) as usize;
            let tab_width = layout.tab_width;
            Some(
                div()
                    .debug_selector(|| "quick-definition-source".into())
                    .w_full()
                    .h(length(visible as f32 * row_height))
                    .overflow_hidden()
                    .bg(color(c.surface_editor))
                    .child(
                        uniform_list(
                            "quick-definition-rows",
                            loaded.peek.rows.len(),
                            cx.processor(move |view, rows: Range<usize>, _, cx| {
                                let Some(popup) = view.quick_definition.as_ref() else {
                                    return Vec::new();
                                };
                                let Some(loaded) = popup.session.shown() else {
                                    return Vec::new();
                                };
                                let a = cx.global::<ThemeAdapter>();
                                #[cfg(test)]
                                popup.built_rows.set(popup.built_rows.get() + rows.len());
                                rows.map(|row| {
                                    definition_row(
                                        #[cfg(test)]
                                        popup,
                                        loaded,
                                        loaded.peek.rows.start + row,
                                        digits,
                                        columns,
                                        tab_width,
                                        a,
                                    )
                                })
                                .collect()
                            }),
                        )
                        .size_full()
                        .track_scroll(&popup.scroll),
                    ),
            )
        });
        type Control = fn(&mut Foundation, &mut Context<Foundation>);
        let button = |id: &'static str, label: &'static str, handler: Control| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex_shrink_0()
                .px(length(s.space.step_2))
                .rounded(length(s.radius.sm))
                .cursor_pointer()
                .hover(|el| el.bg(color(c.fill_hover)))
                .child(label)
                .on_click(cx.listener(move |view, _, _, cx| handler(view, cx)))
        };
        let panel = div()
            .id("quick-definition")
            .debug_selector(|| "quick-definition".into())
            .w(length(width))
            .max_h(length(max_height))
            .overflow_hidden()
            .occlude()
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|view, _, _, cx| view.close_quick_definition(cx)))
            .bg(color(c.surface_raised))
            .rounded(length(s.radius.md))
            .border(length(border))
            .border_color(color(c.border_subtle))
            .shadow(shadow(a.theme.shadow.popover))
            .font_family(a.ui_family())
            .text_size(length(s.typography.ui_sm.size))
            .line_height(length(s.typography.ui_sm.line))
            .text_color(color(c.text_secondary))
            .child(
                div()
                    .w_full()
                    .h(length(header_height))
                    .px(length(s.space.step_3))
                    .py(length(s.space.step_2))
                    .flex()
                    .items_center()
                    .gap(length(s.space.step_1))
                    .child(
                        div()
                            .debug_selector(move || selector.into())
                            .flex_1()
                            .min_w(length(s.space.step_0))
                            .truncate()
                            .child(label.to_owned()),
                    )
                    .when_some(counter, |el, counter| {
                        el.child(button("quick-definition-previous", "‹", |view, cx| {
                            view.step_quick_definition(false, cx);
                        }))
                        .child(
                            div()
                                .debug_selector(|| "quick-definition-counter".into())
                                .flex_shrink_0()
                                .child(counter),
                        )
                        .child(button(
                            "quick-definition-next",
                            "›",
                            |view, cx| {
                                view.step_quick_definition(true, cx);
                            },
                        ))
                    })
                    .when(ready, |el| {
                        el.child(button(
                            "quick-definition-open",
                            "Open",
                            Self::open_quick_definition,
                        ))
                    }),
            )
            .children(body);
        Some(AnchoredLayer {
            anchor,
            area,
            prefer: Side::Below,
            gap,
            margin,
            bounds: Default::default(),
            child: panel.into_any_element(),
        })
    }
}

fn excerpt_columns(loaded: &Loaded, tab_width: usize) -> usize {
    let tab_width = tab_width.max(1);
    loaded
        .peek
        .rows
        .clone()
        .map(|row| {
            let line = loaded.buffer.slice(loaded.line_range(row)).unwrap();
            line.chunks()
                .flat_map(str::chars)
                .fold(0, |columns, ch| match ch {
                    '\t' => columns + tab_width - columns % tab_width,
                    '\n' => columns,
                    _ => columns + 1,
                })
        })
        .max()
        .unwrap_or(0)
}

fn definition_row(
    #[cfg(test)] popup: &Popup,
    loaded: &Loaded,
    row: usize,
    digits: usize,
    columns: usize,
    tab_width: usize,
    a: &ThemeAdapter,
) -> Stateful<Div> {
    let row_start = loaded.buffer.line_to_byte(row);
    let range = loaded.line_range(row);
    let mut start = range.start;
    if row == loaded.target_row
        && let Some(name) = &loaded.peek.name
        && name.end > start + columns
    {
        start = name
            .start
            .saturating_sub(columns / 3 / tab_width.max(1))
            .max(start);
    }
    let style = Style {
        a,
        line_height: length(a.scales.typography.code_md.line),
        tab_width,
        skip: start - row_start,
        bytes: range
            .end
            .saturating_sub(start)
            .min(columns.saturating_mul(char::MAX.len_utf8())),
    };
    let line = code_preview::line(&loaded.buffer, row, &style);
    #[cfg(test)]
    popup
        .max_shaped_bytes
        .set(popup.max_shaped_bytes.get().max(line.text.len()));
    let spans = &loaded.peek.spans;
    let first = spans.partition_point(|span| span.range.end <= line.range.start);
    let mut runs = Vec::new();
    let mut cursor = 0;
    for span in spans[first..]
        .iter()
        .take_while(|span| span.range.start < line.range.end)
    {
        let Some(display) = line.display(&span.range) else {
            continue;
        };
        let start = display.start.max(cursor);
        if start >= display.end {
            continue;
        }
        if start > cursor {
            runs.push(style.text_run(start - cursor));
        }
        let mut run = style.text_run(display.end - start);
        run.color = color(a.theme.syntax.color_for(span.token.capture()));
        runs.push(run);
        cursor = display.end;
    }
    if cursor < line.text.len() {
        runs.push(style.text_run(line.text.len() - cursor));
    }
    let highlight = loaded
        .peek
        .name
        .as_ref()
        .and_then(|name| line.display(name));
    let marks = Marks {
        highlights: highlight.into_iter().map(|range| (range, true)).collect(),
        runs: Some(runs),
        change: None,
    };
    code_preview::occurrence_row(
        row.into(),
        format!("quick-definition-row-{row}"),
        Some((row + 1, digits)),
        line,
        marks,
        &style,
    )
}
