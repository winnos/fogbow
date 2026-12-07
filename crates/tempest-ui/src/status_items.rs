use gpui::{prelude::*, *};

use crate::{
    agent_chat::AgentStatus,
    foundation::Foundation,
    keep_awake,
    state::{
        dialog::Dialog,
        dock::ToolWindowId,
        keep_awake::{Held, Mode},
        menu::Row,
        runs::Run,
        settings_write::{edit_keep_awake_mode, edit_status_item},
        status_items::{
            Item, Slots, TerminalCounts, count_label, enabled, fit, keep_awake_tooltip,
            visibility_rows,
        },
        tooltip::{Content, Rect},
    },
    status_popover::Kind,
    theme_adapter::{ThemeAdapter, color, length},
    typescript::SettingWrite,
};

const KEEP_AWAKE: &str = "status-item-keep-awake";
const TERMINALS: &str = "status-item-terminals";
pub(crate) const PORTS: &str = "status-item-ports";
pub(crate) const AGENT_CHAT: &str = "status-item-agent-chat";
pub(crate) const OVERFLOW: &str = "status-items-overflow";
const KEEP_AWAKE_CHOICES: [(Mode, &str); 3] = [
    (Mode::Off, "Off"),
    (Mode::WhileRunning, "While Running"),
    (Mode::On, "On"),
];

#[derive(Default)]
pub(crate) struct Widget {
    menu: Option<(usize, Menu)>,
    pub(crate) ports: crate::ports::Host,
    pub(crate) popover: Option<crate::status_popover::Panel>,
    #[cfg(test)]
    pub(crate) task_rows_built: std::cell::Cell<usize>,
}

#[derive(Clone, PartialEq)]
enum Menu {
    Item(Item),
    Visibility,
    Overflow { items: Vec<Item>, anchor: Rect },
}

pub(crate) struct RightGroup {
    children: Vec<AnyElement>,
    cluster: Option<AnyElement>,
    gap: Pixels,
    min_cluster: Pixels,
}

impl RightGroup {
    pub(crate) fn new(a: &ThemeAdapter, cluster: Option<Stateful<Div>>) -> Self {
        let gap = length(a.scales.space.step_4);
        Self {
            children: Vec::new(),
            cluster: cluster.map(IntoElement::into_any_element),
            gap,
            min_cluster: gap + length(a.scales.metric.status_item_slot_width),
        }
    }

    fn style(&self) -> Style {
        Style {
            display: Display::Flex,
            align_items: Some(AlignItems::Center),
            min_size: size(Pixels::ZERO.into(), Length::Auto),
            gap: size(self.gap.into(), self.gap.into()),
            ..Style::default()
        }
    }
}

impl ParentElement for RightGroup {
    fn extend(&mut self, children: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(children);
    }
}

impl IntoElement for RightGroup {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for RightGroup {
    type RequestLayoutState = (Vec<LayoutId>, Option<LayoutId>);
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let children = self
            .children
            .iter_mut()
            .map(|child| child.request_layout(window, cx))
            .collect::<Vec<_>>();
        let cluster = self
            .cluster
            .as_mut()
            .map(|cluster| cluster.request_layout(window, cx));
        let layout =
            window.request_layout(self.style(), children.iter().copied().chain(cluster), cx);
        (layout, (children, cluster))
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (children, cluster): &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let mut origin = window.element_offset();
        if let Some(cluster) = *cluster {
            let size = window.layout_bounds(cluster).size;
            if size.width > Pixels::ZERO && size.width < self.min_cluster {
                // Give an unused partial slot back to the existing segments in this frame.
                let mut empty = cluster_box(size.height, self.gap, Pixels::ZERO).into_any_element();
                let empty_layout = empty.request_layout(window, cx);
                let layout = window.request_layout(
                    Style {
                        justify_content: Some(JustifyContent::FlexEnd),
                        size: bounds.size.map(Into::into),
                        ..self.style()
                    },
                    children.iter().copied().chain([empty_layout]),
                    cx,
                );
                window.compute_layout(layout, bounds.size.map(AvailableSpace::Definite), cx);
                self.cluster = Some(empty);
                origin = bounds.origin;
            }
        }
        window.with_absolute_element_offset(origin, |window| {
            for child in self.children.iter_mut().chain(self.cluster.iter_mut()) {
                child.prepaint(window, cx);
            }
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        for child in self.children.iter_mut().chain(self.cluster.iter_mut()) {
            child.paint(window, cx);
        }
    }
}

fn cluster_box(height: Pixels, gap: Pixels, basis: Pixels) -> Stateful<Div> {
    div()
        .id("status-items")
        .debug_selector(|| "status-items".into())
        .relative()
        .flex()
        .min_w(Pixels::ZERO)
        .h(height)
        .ml(-gap)
        .flex_basis(basis)
        .flex_shrink(1_000.0)
        .overflow_hidden()
}

impl Foundation {
    pub(crate) fn active_status_runs(&self) -> impl Iterator<Item = &Run> {
        self.runs
            .model
            .entries()
            .iter()
            .filter(|run| !run.console_only && run.state.can_stop())
    }

    pub(crate) fn sync_status_items(&mut self, cx: &mut Context<Self>) {
        self.sync_keep_awake(None, cx);
        self.sync_ports(cx);
    }

    pub(crate) fn sync_keep_awake(&self, mode: Option<Mode>, cx: &mut Context<Self>) {
        let active = self.active_status_runs().next().is_some()
            || self.tests.state.running
            || self.debug.session_active();
        crate::keep_awake::sync(cx.entity_id(), mode, active, cx);
    }

    pub(crate) fn status_items_element(
        &self,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let agent = self.agent_chat_status();
        let items: Vec<_> = enabled(&self.settings)
            .into_iter()
            .filter(|&item| item != Item::AgentChat || agent.is_some())
            .collect();
        if items.is_empty() {
            return None;
        }

        let gap = length(a.scales.space.step_4);
        let height = length(a.scales.metric.statusbar_height - a.scales.border.hairline);
        let slots = Slots {
            icon: a.scales.metric.status_item_slot_width,
            count: a.scales.metric.status_item_count_slot_width,
        };
        let basis = gap + length(items.iter().map(|&item| slots.item(item)).sum());
        let elements = items
            .iter()
            .map(|&item| {
                let element = match item {
                    Item::KeepAwake => self.keep_awake_item(a, cx),
                    Item::Terminals => self.terminals_item(a, cx),
                    Item::Ports => self.ports_item(a, cx),
                    Item::BackgroundTasks => self.background_tasks_item(a, cx),
                    Item::AgentChat => self.agent_chat_status_item(agent.as_ref().unwrap(), a, cx),
                };
                (item, element)
            })
            .collect::<Vec<_>>();
        let weak = cx.entity().downgrade();
        let chip = self.tooltips.anchor(
            OVERFLOW,
            Content::Text("More status items".into()),
            overflow_chip(a),
            a,
        );
        Some(
            cluster_box(height, gap, basis).child(
                canvas(
                    move |bounds, window, cx| {
                        // Fit the row in this frame after the right group assigns its width.
                        let available = bounds.size.width - gap;
                        let fit = fit(available.into(), &items, slots);
                        if fit.visible.is_empty() && fit.hidden.is_empty() {
                            return None;
                        }
                        let mut row = div().flex().w_full().h(height).justify_end().children(
                            elements.into_iter().filter_map(|(item, element)| {
                                fit.visible.contains(&item).then_some(element)
                            }),
                        );
                        if !fit.hidden.is_empty() {
                            row = row.child(
                                chip.child(
                                    div()
                                        .font_features(crate::theme_adapter::tabular_figures())
                                        .child(fit.hidden.len().to_string()),
                                )
                                .on_click(move |_, _, cx| {
                                    let _ = weak.update(cx, |this, cx| {
                                        if let Some(anchor) = this.tooltips.bounds_for(OVERFLOW) {
                                            this.toggle_status_items_overflow(
                                                &fit.hidden,
                                                anchor,
                                                cx,
                                            );
                                        }
                                    });
                                }),
                            );
                        }
                        let mut row = row.into_any_element();
                        row.prepaint_as_root(
                            bounds.origin + point(gap, Pixels::ZERO),
                            size(
                                AvailableSpace::Definite(available),
                                AvailableSpace::Definite(bounds.size.height),
                            ),
                            window,
                            cx,
                        );
                        Some(row)
                    },
                    |_, row, window, cx| {
                        if let Some(mut row) = row {
                            row.paint(window, cx);
                        }
                    },
                )
                .absolute()
                .size_full(),
            ),
        )
    }

    fn keep_awake_item(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let held = keep_awake::held(cx);
        let tint = color(if matches!(held, Held::Active | Held::On) {
            a.theme.color.text_primary
        } else {
            a.theme.color.text_secondary
        });
        let element = div()
            .id(KEEP_AWAKE)
            .debug_selector(|| KEEP_AWAKE.into())
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .w(length(a.scales.metric.status_item_slot_width))
            .h_full()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| this.toggle_keep_awake_menu(cx)))
            .child(
                svg()
                    .path("icons/coffee.svg")
                    .size(length(a.scales.metric.icon_sm))
                    .text_color(tint),
            );
        self.tooltips.anchor(
            KEEP_AWAKE,
            Content::Text(keep_awake_tooltip(held)),
            element,
            a,
        )
    }

    fn agent_chat_status_item(
        &self,
        status: &AgentStatus,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let tint = status.tint(a);
        let element = div()
            .id(AGENT_CHAT)
            .debug_selector(|| AGENT_CHAT.into())
            .flex()
            .items_center()
            .justify_center()
            .gap(length(a.scales.space.step_1))
            .flex_shrink_0()
            .w(length(a.scales.metric.status_item_count_slot_width))
            .h_full()
            .cursor_pointer()
            .text_color(tint)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|view, _, window, cx| {
                view.show_tool_window(ToolWindowId::AgentChat, window, cx);
            }))
            .child(
                svg()
                    .path("icons/bot.svg")
                    .size(length(a.scales.metric.icon_sm))
                    .text_color(tint),
            )
            .when(status.working > 1, |row| {
                row.child(count_label(status.working))
            });
        self.tooltips
            .anchor(AGENT_CHAT, Content::Text(status.label.clone()), element, a)
    }

    fn toggle_keep_awake_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(anchor) = self.tooltips.bounds_for(KEEP_AWAKE) {
            self.toggle_keep_awake_menu_at(anchor, cx);
        }
    }

    fn toggle_keep_awake_menu_at(&mut self, anchor: Rect, cx: &mut Context<Self>) {
        let held = keep_awake::held(cx);
        let rows = KEEP_AWAKE_CHOICES
            .iter()
            .enumerate()
            .map(|(index, &(mode, label))| {
                let mut row = Row::choice(label.into(), index);
                row.checked = self.settings.keep_awake_mode == mode;
                if row.checked {
                    row.annotation = match held {
                        Held::Idle => Some("Idle"),
                        Held::Active => Some("Active"),
                        Held::Failed => Some("Unavailable"),
                        Held::Off | Held::On => None,
                    };
                }
                row
            })
            .collect();
        self.toggle_status_item_menu(Item::KeepAwake, anchor, rows, cx);
    }

    fn terminal_counts(&self, cx: &App) -> TerminalCounts {
        TerminalCounts {
            shells: self
                .terminal
                .as_ref()
                .map_or(0, |panel| panel.read(cx).live().count()),
            runs: self.active_status_runs().count(),
        }
    }

    fn terminals_item(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let counts = self.terminal_counts(cx);
        let total = counts.total();
        let tint = color(if total > 0 {
            a.theme.color.text_primary
        } else {
            a.theme.color.text_secondary
        });
        let element = div()
            .id(TERMINALS)
            .debug_selector(|| TERMINALS.into())
            .flex()
            .items_center()
            .justify_center()
            .gap(length(a.scales.space.step_1))
            .flex_shrink_0()
            .w(length(a.scales.metric.status_item_count_slot_width))
            .h_full()
            .cursor_pointer()
            .text_color(tint)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| this.toggle_terminals_menu(cx)))
            .child(
                svg()
                    .path("icons/square-terminal.svg")
                    .size(length(a.scales.metric.icon_sm))
                    .text_color(tint),
            )
            .when(total > 0, |element| {
                element.child(
                    div()
                        .debug_selector(|| "status-item-terminals-count".into())
                        .font_features(crate::theme_adapter::tabular_figures())
                        .child(count_label(total)),
                )
            });
        self.tooltips
            .anchor(TERMINALS, Content::Text(counts.tooltip()), element, a)
    }

    fn toggle_terminals_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(anchor) = self.tooltips.bounds_for(TERMINALS) {
            self.toggle_terminals_menu_at(anchor, cx);
        }
    }

    fn toggle_terminals_menu_at(&mut self, anchor: Rect, cx: &mut Context<Self>) {
        let rows = self
            .terminal_counts(cx)
            .labels()
            .into_iter()
            .enumerate()
            .map(|(index, label)| Row::choice(label, index))
            .collect();
        self.toggle_status_item_menu(Item::Terminals, anchor, rows, cx);
    }

    fn ports_item(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Stateful<Div> {
        let count = self.status_items.ports.rows.len();
        let power_save = self.power_save();
        let tint = if power_save {
            self.highlighting_status_tint(a)
        } else if count > 0 {
            color(a.theme.color.text_primary)
        } else {
            color(a.theme.color.text_secondary)
        };
        let tooltip = if power_save {
            "Port scan paused in Power Save".into()
        } else {
            format!("Ports — {count} listening")
        };
        let element = div()
            .id(PORTS)
            .debug_selector(|| PORTS.into())
            .flex()
            .items_center()
            .justify_center()
            .gap(length(a.scales.space.step_1))
            .flex_shrink_0()
            .w(length(a.scales.metric.status_item_count_slot_width))
            .h_full()
            .cursor_pointer()
            .text_color(tint)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| this.toggle_ports_popover(cx)))
            .child(
                svg()
                    .path("icons/plug.svg")
                    .size(length(a.scales.metric.icon_sm))
                    .text_color(tint),
            )
            .when(count > 0, |element| {
                element.child(
                    div()
                        .debug_selector(|| "status-item-ports-count".into())
                        .font_features(crate::theme_adapter::tabular_figures())
                        .child(count_label(count)),
                )
            });
        self.tooltips
            .anchor(PORTS, Content::Text(tooltip), element, a)
    }

    fn toggle_status_item_menu(
        &mut self,
        item: Item,
        anchor: Rect,
        rows: Vec<Row>,
        cx: &mut Context<Self>,
    ) {
        if self.status_item_menu_visible()
            && self
                .status_items
                .menu
                .as_ref()
                .is_some_and(|(_, target)| *target == Menu::Item(item))
        {
            self.dismiss_menu(cx);
            return;
        }
        if self.action_context().dialog_open {
            return;
        }
        self.commit_composition();
        self.open_choice_menu(rows, anchor, cx);
        self.status_items.menu = Some((self.menu_generation, Menu::Item(item)));
    }

    fn toggle_status_items_overflow(
        &mut self,
        items: &[Item],
        anchor: Rect,
        cx: &mut Context<Self>,
    ) {
        if self.status_item_menu_visible()
            && self
                .status_items
                .menu
                .as_ref()
                .is_some_and(|(_, target)| matches!(target, Menu::Overflow { .. }))
        {
            self.dismiss_menu(cx);
            return;
        }
        if self.action_context().dialog_open {
            return;
        }
        let rows = items
            .iter()
            .enumerate()
            .map(|(index, &item)| {
                let count = match item {
                    Item::KeepAwake => None,
                    Item::Terminals => Some(self.terminal_counts(cx).total()),
                    Item::Ports => Some(self.status_items.ports.rows.len()),
                    Item::BackgroundTasks => Some(self.background_tasks(cx).count()),
                    Item::AgentChat => None,
                };
                let name = item.title();
                Row::choice(
                    count.map_or_else(|| name.into(), |count| format!("{name} — {count}")),
                    index,
                )
            })
            .collect();
        self.commit_composition();
        self.open_choice_menu(rows, anchor, cx);
        self.status_items.menu = Some((
            self.menu_generation,
            Menu::Overflow {
                items: items.to_vec(),
                anchor,
            },
        ));
    }

    pub(crate) fn open_status_items_context_menu(
        &mut self,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let context = self.action_context();
        if context.dialog_open || context.popup_open {
            return;
        }
        self.commit_composition();
        self.open_choice_menu(
            visibility_rows(&self.settings, keep_awake::held(cx)),
            Rect {
                x: position.x.into(),
                y: position.y.into(),
                ..Rect::default()
            },
            cx,
        );
        self.status_items.menu = Some((self.menu_generation, Menu::Visibility));
    }

    pub(crate) fn status_item_menu_visible(&self) -> bool {
        self.menu.is_some()
            && self
                .status_items
                .menu
                .as_ref()
                .is_some_and(|(generation, _)| *generation == self.menu_generation)
    }

    pub(crate) fn pick_status_item_menu(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((_, target)) = self.status_items.menu.clone() else {
            return;
        };
        self.clear_menu(cx);
        match (target, index) {
            (Menu::Item(Item::KeepAwake), _) => {
                if let Some(&(mode, _)) = KEEP_AWAKE_CHOICES.get(index) {
                    self.choose_keep_awake_mode(mode, cx);
                }
            }
            (Menu::Item(Item::Terminals), 0) => {
                self.show_tool_window(ToolWindowId::Terminal, window, cx);
                self.ensure_shell_session(window, cx);
            }
            (Menu::Item(Item::Terminals), 1) => {
                self.show_tool_window(ToolWindowId::Run, window, cx)
            }
            (Menu::Visibility, _) => {
                if let Some(&item) = Item::ALL.get(index) {
                    self.toggle_status_item_visibility(item, cx);
                }
            }
            (Menu::Overflow { items, anchor }, _) => {
                if let Some(&item) = items.get(index)
                    && item.is_enabled(&self.settings)
                {
                    match item {
                        Item::KeepAwake => self.toggle_keep_awake_menu_at(anchor, cx),
                        Item::Terminals => self.toggle_terminals_menu_at(anchor, cx),
                        Item::Ports => self.toggle_ports_popover_at(anchor, cx),
                        Item::BackgroundTasks => {
                            self.toggle_status_popover(Kind::BackgroundTasks, anchor, cx);
                        }
                        Item::AgentChat => {
                            self.show_tool_window(ToolWindowId::AgentChat, window, cx)
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn toggle_status_item_visibility(&mut self, item: Item, cx: &mut Context<Self>) {
        let visible = !item.is_enabled(&self.settings);
        if let Err((title, detail)) = self.write_setting(
            |source| edit_status_item(source, item.key(), visible),
            SettingWrite::Setting(item.title()),
            cx,
        ) {
            self.replace_dialog(Some(Dialog::notice(title.into(), detail)));
            cx.notify();
        }
    }

    fn choose_keep_awake_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if let Err((title, detail)) = self.write_setting(
            |source| edit_keep_awake_mode(source, mode),
            SettingWrite::Setting("Keep Awake"),
            cx,
        ) {
            self.replace_dialog(Some(Dialog::notice(title.into(), detail)));
            cx.notify();
        }
    }
}

fn overflow_chip(a: &ThemeAdapter) -> Stateful<Div> {
    let tint = color(a.theme.color.text_secondary);
    div()
        .id(OVERFLOW)
        .debug_selector(|| OVERFLOW.into())
        .flex()
        .items_center()
        .justify_center()
        .gap(length(a.scales.space.step_1))
        .flex_shrink_0()
        .w(length(a.scales.metric.status_item_slot_width))
        .h_full()
        .cursor_pointer()
        .text_color(tint)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            svg()
                .path("icons/ellipsis.svg")
                .size(length(a.scales.metric.icon_sm))
                .text_color(tint),
        )
}
