use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        dock::ToolWindowId,
        documents::DocumentId,
        outline::Status,
        structure::Structure,
        symbols::{Ink, glyph},
        virtual_tree::Key,
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub(crate) document: DocumentId,
    version: u64,
    generation: u64,
    epoch: u64,
}

#[derive(Default)]
pub(crate) struct StructureWindow {
    pub(crate) model: Structure,
    pub(crate) scroll: UniformListScrollHandle,
    pub(crate) adopted: Option<Stamp>,
    building: Option<(Stamp, Task<()>)>,
    followed_caret: Option<(Stamp, u64, usize)>,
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
        if self.structure.adopted == Some(stamp) {
            self.sync_structure_caret(stamp);
            return;
        }
        if self
            .structure
            .building
            .as_ref()
            .is_some_and(|(building, _)| *building == stamp)
        {
            return;
        }
        let Some(outline) = self.active_outline().1 else {
            return;
        };
        let data = outline.data.clone();
        let options = self.structure.model.options;
        #[cfg(test)]
        let gate = BUILD_GATE.with(|gate| gate.borrow_mut().take());
        let task = cx.spawn(async move |this, cx| {
            let built = cx
                .background_executor()
                .spawn(async move { Structure::build(&data, options, None) })
                .await;
            #[cfg(test)]
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            let _ = this.update(cx, |this, cx| {
                if this.structure_stamp() != Some(stamp) {
                    return;
                }
                let structure = &mut this.structure;
                structure.building = None;
                if structure.adopted.is_none_or(|old| {
                    old.document != stamp.document
                        || old.epoch != stamp.epoch
                        || old.generation != stamp.generation
                }) {
                    structure.model.clear();
                    structure.scroll.scroll_to_item(0, ScrollStrategy::Top);
                }
                structure.model.adopt(built, false);
                structure.adopted = Some(stamp);
                structure.followed_caret = None;
                cx.notify();
            });
        });
        self.structure.building = Some((stamp, task));
    }

    fn sync_structure_caret(&mut self, stamp: Stamp) {
        if !self.structure.model.autoscroll {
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
                .lsp_status
                .connection
                .as_ref()
                .is_some_and(|connection| connection.generation == stamp.generation)
    }

    pub(crate) fn structure_window_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        if !self.tool_window_focused(ToolWindowId::Structure)
            || event.keystroke.modifiers != Modifiers::default()
            || !matches!(key, "up" | "down" | "left" | "right" | "enter" | "escape")
        {
            return false;
        }
        if key == "escape" {
            self.focus_editor(window, cx);
            return true;
        }
        if !self
            .structure
            .adopted
            .is_some_and(|stamp| self.structure_rows_match(stamp))
        {
            return true;
        }
        let model = &mut self.structure.model;
        let selected = model.visible().selected().cloned();
        match key {
            "enter" => {
                if let Some(selected) = selected {
                    self.activate_structure_row(&selected, true, window, cx);
                }
                return true;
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
        true
    }

    pub(crate) fn structure_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let rows = self.structure.model.visible().len();
        let stamp = self
            .structure
            .adopted
            .filter(|&stamp| self.structure_rows_match(stamp));
        let status = self.active_outline().0;
        let message = status.message().or_else(|| {
            (status == Status::Ready && stamp.is_some() && rows == 0)
                .then_some(Status::NoLanguage.message().unwrap())
        });
        div()
            .id("structure-window")
            .debug_selector(|| "structure-window".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h(length(a.scales.space.step_0))
            .overflow_hidden()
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
            .into_any_element()
    }

    fn structure_toolbar(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Div {
        let c = &a.theme.color;
        let s = &a.scales;
        div().flex().px(length(s.metric.dock_tab_padding_x)).child(
            div()
                .id("structure-autoscroll")
                .debug_selector(|| "structure-autoscroll".into())
                .flex()
                .items_center()
                .flex_shrink_0()
                .h(length(s.metric.toolbar_button_height))
                .px(length(s.space.step_2))
                .rounded(length(s.radius.sm))
                .cursor_pointer()
                .when(self.structure.model.autoscroll, |el| {
                    el.bg(color(c.fill_active))
                        .text_color(color(c.text_primary))
                })
                .when(!self.structure.model.autoscroll, |el| {
                    el.text_color(color(c.text_muted))
                        .hover(|el| el.bg(color(c.fill_hover)))
                })
                .child("Autoscroll")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.focus_tool_window(ToolWindowId::Structure, window, cx);
                    this.structure.model.autoscroll = !this.structure.model.autoscroll;
                    this.structure.followed_caret = None;
                    cx.notify();
                })),
        )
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
                    .child(crate::state::label::single_line(&symbol.name)),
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
            self.navigate_outline_byte(symbol.selection.start, focus_editor, window, cx);
            let doc = self.documents.active().unwrap();
            self.structure.followed_caret =
                Some((stamp, doc.version, doc.selections.selections[0].head));
        }
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static ROWS_RENDERED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static BUILD_GATE: std::cell::RefCell<Option<tokio::sync::oneshot::Receiver<()>>> = const { std::cell::RefCell::new(None) };
}
