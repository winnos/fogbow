use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        analysis::Level,
        menu::Row,
        tooltip::{Content, Rect},
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};

fn level_label(level: Level) -> &'static str {
    match level {
        Level::All => "All problems",
        Level::Syntax => "Syntax only",
        Level::None => "None",
    }
}

#[derive(Default)]
pub(crate) struct Status {
    bounds: Rc<Cell<Rect>>,
    menu_generation: Option<usize>,
    pub(crate) hidden: bool,
}

pub(crate) fn register(
    element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    element.when(
        ActionId::HighlightingLevel.spec().enabled(context, true),
        |element| {
            element.on_action(cx.listener(|this, _: &actions::HighlightingLevel, _, cx| {
                this.toggle_highlighting_menu(cx);
            }))
        },
    )
}

impl Foundation {
    pub fn hide_highlighting_widget_for_driver(&mut self) {
        self.analysis_status.hidden = true;
    }

    pub(crate) fn toggle_highlighting_menu(&mut self, cx: &mut Context<Self>) {
        let context = self.action_context();
        let anchor = self.analysis_status.bounds.get();
        if anchor.width <= 0. || !ActionId::HighlightingLevel.spec().enabled(&context, true) {
            return;
        }
        if self.menu.is_some() && self.analysis_status.menu_generation == Some(self.menu_generation)
        {
            self.dismiss_menu(cx);
            return;
        }
        let current = self.highlighting_level();
        let mut rows: Vec<_> = [
            (Level::All, ActionId::HighlightAllProblems),
            (Level::Syntax, ActionId::HighlightSyntaxOnly),
            (Level::None, ActionId::HighlightNone),
        ]
        .into_iter()
        .map(|(level, action)| {
            let mut row = Row::action(action, &context, true);
            row.label = Some(level_label(level).into());
            row.annotation = (current == Some(level)).then_some("✓");
            row
        })
        .collect();
        rows.push(Row::separator());
        let mut power_save = Row::action(ActionId::TogglePowerSave, &context, true);
        power_save.annotation = self.power_save().then_some("✓");
        rows.push(power_save);
        self.commit_composition();
        self.open_choice_menu(rows, anchor, cx);
        self.analysis_status.menu_generation = Some(self.menu_generation);
    }

    pub(crate) fn highlighting_status_tint(&self, a: &ThemeAdapter) -> Hsla {
        color(if self.power_save() {
            a.theme.color.text_disabled
        } else {
            a.theme.color.text_secondary
        })
    }

    pub(crate) fn highlighting_status(&self, a: &ThemeAdapter) -> Option<Stateful<Div>> {
        if self.analysis_status.hidden {
            return None;
        }
        let level = self.highlighting_level()?;
        let (icon, selector) = match level {
            Level::All => ("icons/highlighting-all.svg", "highlighting-icon-all"),
            Level::Syntax => ("icons/highlighting-syntax.svg", "highlighting-icon-syntax"),
            Level::None => ("icons/highlighting-none.svg", "highlighting-icon-none"),
        };
        let label = level_label(level);
        let power_save = self.power_save();
        let tooltip = if power_save {
            "Power Save Mode limits this file to syntax errors · the TypeScript server still analyses open files".into()
        } else {
            format!("Highlighting: {label}")
        };
        let bounds = self.analysis_status.bounds.clone();
        let s = &a.scales;
        let tint = self.highlighting_status_tint(a);
        let widget = div()
            .id("highlighting-level")
            .debug_selector(|| "highlighting-level".into())
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(length(s.space.step_1))
            .cursor_pointer()
            .text_color(tint)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, window, cx| {
                window.dispatch_action(Box::new(actions::HighlightingLevel), cx)
            })
            .child(
                svg()
                    .path(icon)
                    .debug_selector(move || selector.into())
                    .size(length(s.metric.icon_sm))
                    .text_color(tint),
            )
            .when(!power_save && level != Level::All, |widget| {
                widget.child(
                    div()
                        .debug_selector(|| "highlighting-level-label".into())
                        .child(label),
                )
            })
            .child(
                canvas(
                    move |rect, _, _| {
                        bounds.set(Rect {
                            x: rect.origin.x.into(),
                            y: rect.origin.y.into(),
                            width: rect.size.width.into(),
                            height: rect.size.height.into(),
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top(length(s.space.step_0))
                .left(length(s.space.step_0))
                .size_full(),
            );
        Some(
            self.tooltips
                .anchor("highlighting-level", Content::Text(tooltip), widget, a),
        )
    }

    pub(crate) fn power_save_status(&self, a: &ThemeAdapter) -> Option<Stateful<Div>> {
        self.power_save().then(|| {
            let tint = color(a.theme.color.status_power_save);
            div()
                .id("power-save-indicator")
                .debug_selector(|| "power-save-indicator".into())
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(length(a.scales.space.step_1))
                .cursor_pointer()
                .text_color(tint)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(|_, window, cx| {
                    window.dispatch_action(Box::new(actions::TogglePowerSave), cx)
                })
                .child(
                    svg()
                        .path("icons/power-save.svg")
                        .size(length(a.scales.metric.icon_sm))
                        .text_color(tint),
                )
                .child("Power Save")
        })
    }
}
