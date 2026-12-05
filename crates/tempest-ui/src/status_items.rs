use gpui::{prelude::*, *};

use crate::{
    foundation::Foundation,
    keep_awake,
    state::{
        dialog::Dialog,
        keep_awake::{Held, Mode},
        menu::Row,
        runs::Run,
        settings_write::edit_keep_awake_mode,
        status_items::{Item, enabled, keep_awake_tooltip},
        tooltip::Content,
    },
    theme_adapter::{ThemeAdapter, color, length},
    typescript::SettingWrite,
};

const KEEP_AWAKE: &str = "status-item-keep-awake";
const KEEP_AWAKE_CHOICES: [(Mode, &str); 3] = [
    (Mode::Off, "Off"),
    (Mode::WhileRunning, "While Running"),
    (Mode::On, "On"),
];

#[derive(Default)]
pub(crate) struct Widget {
    menu_generation: Option<usize>,
}

impl Foundation {
    pub(crate) fn active_status_runs(&self) -> impl Iterator<Item = &Run> {
        self.runs
            .model
            .entries()
            .iter()
            .filter(|run| !run.console_only && run.state.can_stop())
    }

    pub(crate) fn sync_status_items(&self, cx: &mut Context<Self>) {
        self.sync_keep_awake(None, cx);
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
        let basis = if keep_awake {
            gap + length(a.scales.metric.status_item_slot_width)
        } else {
            Pixels::ZERO
        };
        let row = keep_awake.then(|| {
            div()
                .flex()
                .h(height)
                .child(self.keep_awake_item(a, cx))
                .into_any_element()
        });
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
                            let mut row = row.filter(|_| bounds.size.width >= basis)?;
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
        let Some(anchor) = self.tooltips.bounds_for(KEEP_AWAKE) else {
            return;
        };
        if self.status_item_menu_visible() {
            self.dismiss_menu(cx);
            return;
        }
        if self.action_context().dialog_open {
            return;
        }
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
        self.commit_composition();
        self.open_choice_menu(rows, anchor, cx);
        self.status_items.menu_generation = Some(self.menu_generation);
    }

    pub(crate) fn status_item_menu_visible(&self) -> bool {
        self.menu.is_some() && self.status_items.menu_generation == Some(self.menu_generation)
    }

    pub(crate) fn pick_status_item_menu(
        &mut self,
        index: usize,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(&(mode, _)) = KEEP_AWAKE_CHOICES.get(index) else {
            return;
        };
        self.clear_menu(cx);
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
