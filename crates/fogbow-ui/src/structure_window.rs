use crate::{
    actions,
    commit_panel::{self, Check},
    foundation::Foundation,
    popup::{QueryPaint, paint_query},
    state::{
        actions::{ActionContext, ActionId},
        dock::ToolWindowId,
        documents::DocumentId,
        line_input::LineInput,
        measurement::Target,
        outline::Status,
        structure::{Options, Row, Structure},
        symbols::{Ink, glyph},
        virtual_tree::Key,
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};
use std::{
    cell::Cell,
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub(crate) document: DocumentId,
    version: u64,
    generation: u64,
    epoch: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Presentation {
    query: String,
    options: Options,
}

struct BuildJob {
    stamp: Stamp,
    presentation: Presentation,
    cancelled: Arc<AtomicBool>,
    _task: Task<()>,
}

impl Drop for BuildJob {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

pub(crate) struct StructureWindow {
    pub(crate) model: Structure,
    pub(crate) scroll: UniformListScrollHandle,
    pub(crate) adopted: Option<Stamp>,
    building: Option<BuildJob>,
    followed_caret: Option<(Stamp, u64, usize)>,
    presented: Presentation,
    pub(crate) filter: LineInput,
    filter_focus: FocusHandle,
    filter_focused: bool,
    filter_bounds: Cell<Option<Bounds<Pixels>>>,
    filter_scroll: Cell<f32>,
}

impl StructureWindow {
    pub(crate) fn new(cx: &mut Context<Foundation>) -> Self {
        Self {
            model: Structure::default(),
            scroll: UniformListScrollHandle::new(),
            adopted: None,
            building: None,
            followed_caret: None,
            presented: Presentation::default(),
            filter: LineInput::default(),
            filter_focus: cx.focus_handle(),
            filter_focused: false,
            filter_bounds: Cell::default(),
            filter_scroll: Cell::default(),
        }
    }

    fn presentation(&self) -> Presentation {
        Presentation {
            query: self.filter.text(),
            options: self.model.options,
        }
    }

    #[cfg(test)]
    pub(crate) fn build_cancellation(&self) -> Option<Arc<AtomicBool>> {
        self.building.as_ref().map(|job| job.cancelled.clone())
    }
}

pub(crate) fn register(
    element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    element.when(
        ActionId::Structure.spec().enabled(context, true),
        |element| {
            element.on_action(cx.listener(|this, _: &actions::Structure, window, cx| {
                this.toggle_tool_window(ToolWindowId::Structure, window, cx);
            }))
        },
    )
}

impl Foundation {
    pub(crate) fn structure_stamp(&self) -> Option<Stamp> {
        let outline = self.active_outline().1?;
        Some(Stamp {
            document: self.documents.active?,
            version: outline.version,
            generation: outline.generation,
            epoch: self.lsp_epoch,
        })
    }

    pub(crate) fn sync_structure_window(&mut self, cx: &mut Context<Self>) {
        if !self.dock.showing(ToolWindowId::Structure) {
            self.structure.building = None;
            self.structure.followed_caret = None;
            return;
        }
        let Some(stamp) = self.structure_stamp() else {
            self.structure.building = None;
            if self
                .structure
                .adopted
                .is_some_and(|stamp| self.documents.active == Some(stamp.document))
            {
                self.structure.adopted = None;
            }
            return;
        };
        let presentation = self.structure.presentation();
        if self.structure.adopted == Some(stamp) && self.structure.presented == presentation {
            self.structure.building = None;
            self.sync_structure_caret(stamp);
            return;
        }
        if self
            .structure
            .building
            .as_ref()
            .is_some_and(|job| job.stamp == stamp && job.presentation == presentation)
        {
            return;
        }
        let Some(outline) = self.active_outline().1 else {
            return;
        };
        let data = outline.data.clone();
        let measure_rust = self
            .documents
            .get(stamp.document)
            .is_some_and(|doc| crate::rust_perf::measuring(&doc.path));
        self.structure.building = None;
        let cancelled = Arc::new(AtomicBool::new(false));
        let cancel = cancelled.clone();
        let requested = presentation.clone();
        #[cfg(test)]
        let gate = BUILD_GATE.with(|gate| gate.borrow_mut().take());
        let task = cx.spawn(async move |this, cx| {
            let query = requested.query.clone();
            let options = requested.options;
            let filtered = !query.is_empty();
            let built = cx
                .background_executor()
                .spawn(async move {
                    let cancelled = || cancel.load(Ordering::Relaxed);
                    let matches = if filtered {
                        Some(data.matching(&query, cancelled)?)
                    } else {
                        None
                    };
                    (!cancelled()).then(|| Structure::build(&data, options, matches.as_deref()))
                })
                .await;
            #[cfg(test)]
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            let _ = this.update(cx, |this, cx| {
                let Some(built) = built else {
                    return;
                };
                if !this.dock.showing(ToolWindowId::Structure)
                    || this.structure_stamp() != Some(stamp)
                    || this.structure.presentation() != requested
                {
                    return;
                }
                let structure = &mut this.structure;
                structure.building = None;
                if structure.adopted != Some(stamp) {
                    structure.followed_caret = None;
                }
                if structure.adopted.is_none_or(|old| {
                    old.document != stamp.document
                        || old.epoch != stamp.epoch
                        || old.generation != stamp.generation
                }) {
                    structure.model.clear();
                    structure.scroll.scroll_to_item(0, ScrollStrategy::Top);
                }
                let started = this
                    .outline
                    .measurement_owns(stamp.document)
                    .then(crate::measurement::now);
                structure.model.adopt(built, filtered);
                if filtered {
                    let tree = structure.model.visible_mut();
                    if tree.selected().is_none() {
                        let first_match = tree.rows().iter().find(|row| {
                            tree.get(&row.key)
                                .is_some_and(|symbol| !symbol.positions.is_empty())
                        });
                        tree.select(first_match.map(|row| row.key.clone()));
                    }
                }
                structure.adopted = Some(stamp);
                structure.presented = requested;
                if let Some(started) = started {
                    let adopted = crate::measurement::now();
                    crate::measurement::record(|m| {
                        if let Some(run) = &mut m.structure_nav {
                            run.adopted(
                                stamp.document,
                                &structure.presented.query,
                                started,
                                adopted,
                            );
                        }
                    });
                }
                if measure_rust {
                    crate::rust_perf::structure_adopted(
                        &structure.presented.query,
                        structure.model.visible().len(),
                    );
                }
                cx.notify();
            });
        });
        self.structure.building = Some(BuildJob {
            stamp,
            presentation,
            cancelled,
            _task: task,
        });
    }

    fn sync_structure_caret(&mut self, stamp: Stamp) {
        if !self.structure.model.autoscroll || !self.structure.presented.query.is_empty() {
            return;
        }
        let doc = self.documents.active().unwrap();
        let head = doc.selections.selections[0].head;
        let caret = Some((stamp, doc.version, head));
        if self.structure.followed_caret == caret {
            return;
        }
        self.structure.followed_caret = caret;
        let Some(outline) = self.active_outline().1 else {
            return;
        };
        let Some(node) = outline.data.innermost_at(outline.snapshot_byte(head)) else {
            return;
        };
        let tree = self.structure.model.visible();
        if tree
            .selected()
            .and_then(|key| tree.get(key))
            .and_then(|row| row.node)
            != Some(node)
            && let Some(index) = self.structure.model.reveal(node)
        {
            self.structure
                .scroll
                .scroll_to_item(index, ScrollStrategy::Nearest);
        }
    }

    fn structure_rows_match(&self, stamp: Stamp) -> bool {
        self.documents.active == Some(stamp.document)
            && self.lsp_epoch == stamp.epoch
            && self
                .active_outline()
                .1
                .is_some_and(|outline| outline.generation == stamp.generation)
    }

    pub(crate) fn structure_window_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        if !self.structure_tree_focused()
            || event.keystroke.modifiers != Modifiers::default()
            || !matches!(key, "up" | "down" | "left" | "right" | "enter" | "escape")
        {
            return false;
        }
        if key == "escape" {
            self.focus_editor(window, cx);
            return true;
        }
        self.structure_row_key(key, window, cx);
        true
    }

    fn structure_row_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self
            .structure
            .adopted
            .is_some_and(|stamp| self.structure_rows_match(stamp))
        {
            return;
        }
        let model = &mut self.structure.model;
        let selected = model.visible().selected().cloned();
        match key {
            "enter" => {
                if let Some(selected) = selected {
                    self.activate_structure_row(&selected, true, window, cx);
                }
                return;
            }
            "up" | "down" => {
                let tree = model.visible_mut();
                tree.move_selection(if key == "up" { -1 } else { 1 });
                if tree
                    .selected()
                    .and_then(|key| tree.get(key))
                    .is_some_and(|row| row.node.is_none())
                {
                    if key == "up" && tree.len() > 1 {
                        tree.move_selection(-1);
                    } else {
                        tree.select(selected);
                    }
                }
            }
            "left" | "right" => {
                if let Some(selected) = selected
                    && model.visible().expanded().contains(&selected) == (key == "left")
                {
                    model.toggle(&selected);
                }
            }
            _ => unreachable!(),
        }
        let tree = model.visible();
        if let Some(index) = tree
            .rows()
            .iter()
            .position(|row| Some(&row.key) == tree.selected())
        {
            self.structure
                .scroll
                .scroll_to_item(index, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    pub(crate) fn structure_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let rows = self.structure.model.visible().len();
        let stamp = self
            .structure
            .adopted
            .filter(|&stamp| self.structure_rows_match(stamp));
        let status = self.active_outline().0;
        let message = status.message().or_else(|| {
            (status == Status::Ready && stamp.is_some() && rows == 0).then(|| {
                if self.structure.presented.query.is_empty() {
                    Status::NoLanguage.message().unwrap()
                } else {
                    "No matching symbols"
                }
            })
        });
        div()
            .id("structure-window")
            .debug_selector(|| "structure-window".into())
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(length(a.scales.space.step_0))
            .overflow_hidden()
            .child(self.structure_filter_view(a, cx))
            .child(self.structure_toolbar(a, cx))
            .children(message.map(|message| {
                div()
                    .debug_selector(|| "structure-status".into())
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .px(length(a.scales.metric.dock_tab_padding_x))
                    .text_color(color(a.theme.color.text_muted))
                    .child(
                        div()
                            .debug_selector(move || format!("structure-status-{message}"))
                            .child(message),
                    )
            }))
            .children(
                stamp
                    .filter(|_| rows > 0 && status == Status::Ready)
                    .map(|stamp| {
                        uniform_list(
                            "structure-list",
                            rows,
                            cx.processor(move |this, range: Range<usize>, _, cx| {
                                range
                                    .map(|index| this.structure_row(index, stamp, cx))
                                    .collect()
                            }),
                        )
                        .debug_selector(|| "structure-list".into())
                        .flex_1()
                        .min_h(length(a.scales.space.step_0))
                        .w_full()
                        .track_scroll(&self.structure.scroll)
                    }),
            )
            .children(
                stamp
                    .filter(|stamp| {
                        rows > 0
                            && status == Status::Ready
                            && self.outline.measurement_owns(stamp.document)
                    })
                    .map(|stamp| {
                        self.perf_structure_nav_paint(
                            stamp.document,
                            &self.structure.presented.query,
                            rows,
                        )
                    }),
            )
            .children(stamp.and_then(|_| self.web_structure_paint(rows)))
            .when(self.structure_tree_focused(), |view| {
                view.child(self.structure_tree_input(cx))
            })
            .into_any_element()
    }

    fn structure_toolbar(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Div {
        let c = &a.theme.color;
        let s = &a.scales;
        let checkbox = |id: &'static str,
                        check_id: &'static str,
                        label,
                        checked,
                        toggle: fn(&mut StructureWindow)| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex()
                .items_center()
                .flex_shrink_0()
                .gap(length(s.space.step_1))
                .h(length(s.metric.toolbar_button_height))
                .px(length(s.space.step_2))
                .rounded(length(s.radius.sm))
                .cursor_pointer()
                .text_color(color(c.text_primary))
                .hover(|el| el.bg(color(c.fill_hover)))
                .child(
                    commit_panel::checkbox(
                        check_id,
                        if checked { Check::On } else { Check::Off },
                        true,
                        a,
                    )
                    .debug_selector(move || check_id.into()),
                )
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus_tool_window(ToolWindowId::Structure, window, cx);
                    toggle(&mut this.structure);
                    cx.notify();
                }))
        };
        let model = &self.structure.model;
        div()
            .flex()
            .flex_wrap()
            .px(length(s.metric.dock_tab_padding_x))
            .child(checkbox(
                "structure-autoscroll",
                "structure-autoscroll-check",
                "Autoscroll",
                model.autoscroll,
                |structure| {
                    structure.model.autoscroll = !structure.model.autoscroll;
                    structure.followed_caret = None;
                },
            ))
            .child(checkbox(
                "structure-sort",
                "structure-sort-check",
                "Sort A–Z",
                model.options.sort_alphabetically,
                |structure| {
                    let options = &mut structure.model.options;
                    options.sort_alphabetically = !options.sort_alphabetically;
                },
            ))
            .child(checkbox(
                "structure-fields",
                "structure-fields-check",
                "Fields",
                model.options.show_fields,
                |structure| {
                    let options = &mut structure.model.options;
                    options.show_fields = !options.show_fields;
                },
            ))
    }

    fn structure_row(&self, index: usize, stamp: Stamp, cx: &Context<Self>) -> Stateful<Div> {
        #[cfg(test)]
        ROWS_RENDERED.set(ROWS_RENDERED.get() + 1);
        let a = cx.global::<ThemeAdapter>();
        let c = &a.theme.color;
        let s = &a.scales;
        let tree = self.structure.model.visible();
        let row = &tree.rows()[index];
        let symbol = tree.get(&row.key).expect("visible structure row");
        let key = &row.key;
        let selected = tree.selected() == Some(key);
        let element = div()
            .id(("structure-row", index))
            .debug_selector(move || {
                if selected {
                    format!("structure-selected-row-{index}")
                } else {
                    format!("structure-row-{index}")
                }
            })
            .flex()
            .items_center()
            .h(length(s.metric.tree_row_height))
            .w_full()
            .pl(length(
                s.metric.dock_tab_padding_x + row.depth as f32 * s.metric.tree_indent,
            ))
            .pr(length(s.metric.dock_tab_padding_x))
            .gap(length(s.space.step_2));
        if symbol.node.is_none() {
            return element
                .text_color(color(c.text_muted))
                .child(symbol.name.clone());
        }
        let (icon, ink) = glyph(symbol.kind);
        let tint = a.theme.syntax.color_for(match ink {
            Ink::Type => "type",
            Ink::Keyword => "keyword",
            Ink::Function => "function",
            Ink::Property => "property",
            Ink::Constant => "constant",
            Ink::Variable => "variable",
        });
        let disclosure = div()
            .flex()
            .h_full()
            .w(length(s.metric.tree_chevron_box))
            .items_center()
            .justify_center()
            .flex_shrink_0();
        let selection = key.clone();
        element
            .when(selected, |el| el.bg(color(c.fill_selected)))
            .when(!selected, |el| el.hover(|el| el.bg(color(c.fill_hover))))
            .child(if row.expandable {
                let toggle = key.clone();
                disclosure
                    .id(("structure-disclosure", index))
                    .debug_selector(move || format!("structure-disclosure-{index}"))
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
                        if this.select_structure_row(stamp, &toggle, window, cx) {
                            this.structure.model.toggle(&toggle);
                        }
                        cx.stop_propagation();
                    }))
                    .into_any_element()
            } else {
                disclosure.into_any_element()
            })
            .child(
                div()
                    .debug_selector(move || format!("structure-glyph-{index}-{icon}"))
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
                    .min_w(length(s.space.step_0))
                    .truncate()
                    .when(symbol.deprecated, |el| el.text_color(color(c.text_muted)))
                    .child(structure_name(symbol, a)),
            )
            .children(symbol.detail.as_ref().map(|detail| {
                div()
                    .min_w(length(s.space.step_0))
                    .truncate()
                    .text_color(color(c.text_secondary))
                    .child(crate::state::label::single_line(detail))
            }))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if this.select_structure_row(stamp, &selection, window, cx) {
                    this.activate_structure_row(&selection, event.click_count() >= 2, window, cx);
                }
            }))
    }

    pub(crate) fn select_structure_row(
        &mut self,
        stamp: Stamp,
        key: &Key,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.structure.adopted != Some(stamp)
            || !self.structure_rows_match(stamp)
            || !self.dock.showing(ToolWindowId::Structure)
        {
            return false;
        }
        self.focus_tool_window(ToolWindowId::Structure, window, cx);
        self.structure.model.visible_mut().select(Some(key.clone()));
        cx.notify();
        true
    }

    fn activate_structure_row(
        &mut self,
        key: &Key,
        focus_editor: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(stamp) = self
            .structure
            .adopted
            .filter(|&stamp| self.structure_stamp() == Some(stamp))
        else {
            return;
        };
        if let Some(node) = self
            .structure
            .model
            .visible()
            .get(key)
            .and_then(|row| row.node)
            && let Some(outline) = self.active_outline().1
            && let Some(symbol) = outline.data.nodes.get(node as usize)
        {
            let byte = outline.live_byte(symbol.selection.start);
            self.navigate_outline_byte(byte, focus_editor, window, cx);
            if self.structure.presented.query.is_empty() {
                let doc = self.documents.active().unwrap();
                self.structure.followed_caret =
                    Some((stamp, doc.version, doc.selections.selections[0].head));
            }
        }
    }
}

impl Foundation {
    pub(crate) fn structure_filter_focused(&self) -> bool {
        self.structure.filter_focused && self.structure_input_focused()
    }

    pub(crate) fn structure_tree_focused(&self) -> bool {
        !self.structure.filter_focused && self.structure_input_focused()
    }

    fn structure_input_focused(&self) -> bool {
        self.tool_window_focused(ToolWindowId::Structure)
            && self.clone_dialog.is_none()
            && !self.project_prompt_open
    }

    pub(crate) fn focus_structure_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_tool_window(ToolWindowId::Structure, window, cx);
        self.structure.filter_focused = true;
        self.input.line_bounds = self.structure.filter_bounds.get();
        window.focus(&self.structure.filter_focus, cx);
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.structure.filter_focus);
    }

    pub(crate) fn blur_structure_filter(&mut self) {
        if self.structure_filter_focused() {
            self.commit_composition();
        }
        if std::mem::take(&mut self.structure.filter_focused) {
            self.structure.filter.composition = None;
            self.input.line_bounds = None;
        }
    }

    fn structure_tree_input(&self, cx: &Context<Self>) -> impl IntoElement {
        let owner = cx.entity();
        let focus = self.focus_handle.clone();
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let bounds = owner
                    .read(cx)
                    .structure
                    .filter_bounds
                    .get()
                    .unwrap_or(bounds);
                window.handle_input(&focus, ElementInputHandler::new(bounds, owner), cx);
            },
        )
        .absolute()
        .size_full()
    }

    fn structure_filter_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let owner = cx.entity();
        let c = &a.theme.color;
        let s = &a.scales;
        div()
            .id("structure-filter")
            .debug_selector(|| "structure-filter".into())
            .track_focus(&self.structure.filter_focus)
            .w_full()
            .flex_shrink_0()
            .h(length(s.metric.tree_row_height))
            .border_b(length(s.border.hairline))
            .border_color(color(if self.structure_filter_focused() {
                c.focus_ring
            } else {
                c.border_subtle
            }))
            .bg(color(c.surface_editor))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        let input = owner.update(cx, |view, cx| {
                            let structure = &view.structure;
                            let text_bounds = paint_query(
                                view,
                                QueryPaint {
                                    input: &structure.filter,
                                    placeholder: "Filter symbols",
                                    scroll: &structure.filter_scroll,
                                    target: Target::LineInput {
                                        session: 0,
                                        revision: structure.filter.revision,
                                        generation: view.input.composition_generation,
                                    },
                                },
                                bounds,
                                window,
                                cx,
                            );
                            structure.filter_bounds.set(Some(text_bounds));
                            view.structure_filter_focused().then(|| {
                                view.input.line_bounds = Some(text_bounds);
                                (structure.filter_focus.clone(), text_bounds)
                            })
                        });
                        if let Some((focus, text_bounds)) = input {
                            window.handle_input(
                                &focus,
                                ElementInputHandler::new(text_bounds, owner.clone()),
                                cx,
                            );
                        }
                    },
                )
                .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, event: &MouseDownEvent, window, cx| {
                    if !view.structure_filter_focused() {
                        view.focus_structure_filter(window, cx);
                    }
                    view.commit_composition();
                    if let Some(index) = view.character_index_for_point(event.position, window, cx)
                    {
                        let input = &mut view.structure.filter;
                        let byte = input.buffer.utf16_offset_to_byte(index);
                        input.select_pointer(byte, event.modifiers.shift, event.click_count);
                    }
                    view.reset_caret(cx);
                    window.notify_text_input_changed(&view.structure.filter_focus);
                    cx.stop_propagation();
                }),
            )
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                if view.structure_filter_focused() && view.structure_filter_key(event, window, cx) {
                    cx.stop_propagation();
                }
            }))
    }

    fn structure_filter_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let marked = self.structure.filter.composition().is_some();
        let plain = event.keystroke.modifiers == Modifiers::default();
        match event.keystroke.key.as_str() {
            "enter" if marked => self.commit_composition(),
            "escape" if marked => self.clear_composition(),
            _ if event.keystroke.modifiers.platform => return false,
            "up" | "down" if marked => return true,
            "enter" | "up" | "down" if plain => {
                if self.structure_presentation_ready() {
                    self.structure_row_key(event.keystroke.key.as_str(), window, cx);
                }
                return true;
            }
            "escape" if plain => {
                let input = &self.structure.filter.buffer;
                let end = input.byte_to_utf16_offset(input.len_bytes());
                if end == 0 {
                    self.focus_tool_window(ToolWindowId::Structure, window, cx);
                } else {
                    self.replace_text_in_range(Some(0..end), "", window, cx);
                }
            }
            _ if !self.line_input_key(event, cx) => return false,
            _ => {}
        }
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.structure.filter_focus);
        true
    }

    pub(crate) fn structure_presentation_ready(&self) -> bool {
        self.structure.adopted.is_some()
            && self.structure.adopted == self.structure_stamp()
            && self.structure.presented == self.structure.presentation()
    }
}

fn structure_name(symbol: &Row, a: &ThemeAdapter) -> StyledText {
    use crate::state::label::single_line;
    let label = single_line(&symbol.name);
    if symbol.positions.is_empty() {
        return StyledText::new(label);
    }
    let positions = symbol
        .name
        .grapheme_indices(true)
        .filter(|(start, _)| symbol.positions.contains(start))
        .map(|(start, grapheme)| {
            if label.len() == symbol.name.len() {
                start..start + grapheme.len()
            } else {
                let start = single_line(&symbol.name[..start]).len();
                start..start + single_line(grapheme).len()
            }
        })
        .collect::<Vec<_>>();
    crate::popup::highlight(&label, &positions, true, a)
}

#[cfg(test)]
thread_local! {
    pub(crate) static ROWS_RENDERED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static BUILD_GATE: std::cell::RefCell<Option<tokio::sync::oneshot::Receiver<()>>> = const { std::cell::RefCell::new(None) };
}
