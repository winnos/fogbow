use gpui::{prelude::*, *};

use crate::{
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
            Item, TerminalCounts, count_label, enabled, keep_awake_tooltip, visibility_rows,
        },
        tooltip::{Content, Rect},
    },
    theme_adapter::{ThemeAdapter, color, length},
    typescript::SettingWrite,
};

const KEEP_AWAKE: &str = "status-item-keep-awake";
const TERMINALS: &str = "status-item-terminals";
pub(crate) const PORTS: &str = "status-item-ports";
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
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    Item(Item),
    Visibility,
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
        let items = enabled(&self.settings);
        if items.is_empty() {
            return None;
        }

        let gap = length(a.scales.space.step_4);
        let height = length(a.scales.metric.statusbar_height - a.scales.border.hairline);
        let keep_awake = items.contains(&Item::KeepAwake);
        let terminals = items.contains(&Item::Terminals);
        let ports = items.contains(&Item::Ports);
        let background_tasks = items.contains(&Item::BackgroundTasks);
        let mut basis = gap;
        if keep_awake {
            basis += length(a.scales.metric.status_item_slot_width);
        }
        basis += length(a.scales.metric.status_item_count_slot_width)
            * (items.len() - usize::from(keep_awake)) as f32;
        let row = {
            div()
                .flex()
                .h(height)
                .children(keep_awake.then(|| self.keep_awake_item(a, cx)))
                .children(terminals.then(|| self.terminals_item(a, cx)))
                .children(ports.then(|| self.ports_item(a, cx)))
                .children(background_tasks.then(|| self.background_tasks_item(a, cx)))
                .into_any_element()
        };
        Some(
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
                .child(
                    canvas(
                        move |bounds, window, cx| {
                            // Fit the row in this frame after the right group assigns its width.
                            if bounds.size.width < basis {
                                return None;
                            }
                            let mut row = row;
                            row.prepaint_as_root(
                                bounds.origin + point(gap, Pixels::ZERO),
                                size(
                                    AvailableSpace::Definite(bounds.size.width - gap),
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

    fn toggle_keep_awake_menu(&mut self, cx: &mut Context<Self>) {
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
        self.toggle_status_item_menu(Item::KeepAwake, KEEP_AWAKE, rows, cx);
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
        let rows = self
            .terminal_counts(cx)
            .labels()
            .into_iter()
            .enumerate()
            .map(|(index, label)| Row::choice(label, index))
            .collect();
        self.toggle_status_item_menu(Item::Terminals, TERMINALS, rows, cx);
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
        selector: &str,
        rows: Vec<Row>,
        cx: &mut Context<Self>,
    ) {
        let Some(anchor) = self.tooltips.bounds_for(selector) else {
            return;
        };
        if self.status_item_menu_visible()
            && self.status_items.menu == Some((self.menu_generation, Menu::Item(item)))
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
                .is_some_and(|(generation, _)| generation == self.menu_generation)
    }

    pub(crate) fn pick_status_item_menu(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((_, target)) = self.status_items.menu else {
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
