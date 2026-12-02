//! Shared action registration and caret-anchored lists for refactorings.
use std::{cell::Cell, ops::Range, path::Path, rc::Rc};

use gpui::{prelude::*, *};

use crate::{
    actions,
    anchored::AnchoredLayer,
    foundation::Foundation,
    popup::highlight,
    state::{
        actions::{ActionContext, ActionId},
        anchored::{Side, room},
        popup::Mode,
        tooltip::Rect,
    },
    theme_adapter::{ThemeAdapter, color, length, shadow},
};

#[derive(Default)]
pub(crate) struct State {
    pub(crate) list_bounds: Rc<Cell<Rect>>,
    pub(crate) surround: Option<crate::surround::Session>,
    pub(crate) postfix_task: Option<Task<()>>,
    pub(crate) postfix_ready: Option<crate::postfix::Prepared>,
    pub(crate) postfix_expression: Option<crate::postfix::Session>,
    pub(crate) postfix_settings_scroll: UniformListScrollHandle,
    pub(crate) postfix_scene_list: Option<(crate::state::documents::DocumentId, u64)>,
    pub(crate) generate: Option<crate::generate::Session>,
    pub(crate) introduce_field: Option<crate::introduce_field::Session>,
    pub(crate) signature: Option<crate::change_signature::Session>,
    pub(crate) safe_delete: Option<crate::safe_delete::Session>,
    pub(crate) safe_delete_request: Option<Task<()>>,
    pub(crate) safe_delete_file: Option<crate::safe_delete::FileSession>,
    pub(crate) safe_delete_scan: Option<crate::safe_delete::FileScan>,
    pub(crate) extract_component: Option<crate::react_refactor::Session>,
}

pub(crate) fn script_language(path: &Path) -> Option<&'static tempest_syntax::LanguageConfig> {
    tempest_syntax::language_for_path(path)
        .filter(|language| matches!(language.id, "typescript" | "tsx" | "javascript"))
}

pub(crate) fn register(
    el: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    el.when(ActionId::SurroundWith.spec().enabled(context, true), |el| {
        el.on_action(cx.listener(|this, _: &actions::SurroundWith, window, cx| {
            this.open_surround_with(window, cx);
        }))
    })
    .when(ActionId::Generate.spec().enabled(context, true), |el| {
        el.on_action(cx.listener(|this, _: &actions::Generate, window, cx| {
            this.open_generate(window, cx);
        }))
    })
    .when(context.popup_open, |el| {
        // Select All is dispatched before raw popup keys.
        el.capture_action(cx.listener(|this, _: &actions::SelectAll, _, cx| {
            if this.owned_popup() == Some(&crate::owned_popup::Owned::GenerateMembers) {
                this.set_all_generate_members(true, cx);
                cx.stop_propagation();
            }
        }))
    })
    .when(
        ActionId::ImplementMembers.spec().enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::ImplementMembers, window, cx| {
                    this.open_generate_command(
                        crate::state::generate::Command::Implement,
                        window,
                        cx,
                    );
                }),
            )
        },
    )
    .when(
        ActionId::OverrideMethods.spec().enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::OverrideMethods, window, cx| {
                    this.open_generate_command(
                        crate::state::generate::Command::Override,
                        window,
                        cx,
                    );
                }),
            )
        },
    )
    .when(
        ActionId::IntroduceField.spec().enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::IntroduceField, window, cx| {
                    this.open_introduce_field(window, cx);
                }),
            )
        },
    )
    .when(
        ActionId::ChangeSignature.spec().enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::ChangeSignature, window, cx| {
                    this.open_change_signature(window, cx);
                }),
            )
        },
    )
    .when(ActionId::SafeDelete.spec().enabled(context, true), |el| {
        el.on_action(cx.listener(|this, _: &actions::SafeDelete, window, cx| {
            this.open_safe_delete(window, cx);
        }))
    })
    .when(
        ActionId::ExtractComponent.spec().enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::ExtractComponent, window, cx| {
                    this.open_extract_component(window, cx);
                }),
            )
        },
    )
    .when(
        ActionId::ConvertToFunctionComponent
            .spec()
            .enabled(context, true),
        |el| {
            el.on_action(cx.listener(
                |this, _: &actions::ConvertToFunctionComponent, window, cx| {
                    this.convert_react_component(
                        crate::state::react_refactor::Conversion::ToFunction,
                        window,
                        cx,
                    );
                },
            ))
        },
    )
    .when(
        ActionId::ConvertToClassComponent
            .spec()
            .enabled(context, true),
        |el| {
            el.on_action(
                cx.listener(|this, _: &actions::ConvertToClassComponent, window, cx| {
                    this.convert_react_component(
                        crate::state::react_refactor::Conversion::ToClass,
                        window,
                        cx,
                    );
                }),
            )
        },
    )
}

pub(crate) struct List {
    pub id: &'static str,
    pub anchor: usize,
    pub placeholder: &'static str,
    pub mnemonic: fn(usize) -> Option<char>,
    pub accept: fn(&mut Foundation, usize, &mut Window, &mut Context<Foundation>),
}

impl Foundation {
    pub(crate) fn refactor_gen_action_context(&self, context: &mut ActionContext) {
        context.script_document = self
            .documents
            .active()
            .is_some_and(|doc| script_language(&doc.path).is_some());
    }

    pub(crate) fn render_refactor_gen_list(
        &self,
        list: List,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let popup = self.popup.as_ref()?;
        let (anchor, area) = self.caret_anchor_rect(list.anchor, window, cx)?;
        let s = &a.scales;
        let c = &a.theme.color;
        let ring = a.theme.shadow.popover.ring;
        let count = popup.state.filtered.len();
        let width = s
            .metric
            .refactor_gen_popup_width
            .min(area.width - 2. * s.space.step_2);
        let List {
            id,
            placeholder,
            mnemonic,
            accept,
            ..
        } = list;
        let show_query = popup.state.mode == Mode::Filter;
        let available = [Side::Above, Side::Below]
            .map(|side| room(anchor, area, side, s.metric.anchored_gap, s.space.step_2));
        let chrome = 2. * s.metric.menu_inset
            + if show_query {
                s.metric.picker_input_height
            } else {
                0.
            };
        let fits =
            ((available[0].max(available[1]) - chrome) / s.metric.picker_row_height) as usize;
        let visible = count
            .max(1)
            .min(fits.max(1))
            .min(s.metric.picker_max_rows as usize);
        let panel = div()
            .id(id)
            .debug_selector(move || id.into())
            .w(length(width.max(0.)))
            .rounded(length(s.radius.md))
            .bg(color(c.surface_raised))
            .shadow(shadow(a.theme.shadow.popover))
            .border(length(ring.width))
            .border_color(color(ring.color))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .when(show_query, |el| {
                el.child(
                    div()
                        .relative()
                        .h(length(s.metric.picker_input_height))
                        .overflow_hidden()
                        .border_b(length(s.border.hairline))
                        .border_color(color(c.border_default))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                this.query_pointer(
                                    event.position,
                                    event.modifiers.shift,
                                    event.click_count,
                                    window,
                                    cx,
                                );
                                this.popup.as_mut().unwrap().query_dragging = true;
                            }),
                        )
                        .child(self.owned_popup_query(placeholder, false, cx)),
                )
            })
            .child(
                div().p(length(s.metric.menu_inset - ring.width)).child(
                    div()
                        .h(length(visible as f32 * s.metric.picker_row_height))
                        .when(count == 0, |el| {
                            el.px(length(s.metric.menu_row_padding_x))
                                .flex()
                                .items_center()
                                .text_color(color(c.text_muted))
                                .child("No matching actions")
                        })
                        .when(count > 0, |el| {
                            el.child(
                                uniform_list(
                                    "refactor-gen-list",
                                    count,
                                    cx.processor(move |this, range: Range<usize>, _, cx| {
                                        range
                                            .map(|row| {
                                                this.refactor_gen_row(row, mnemonic, accept, cx)
                                            })
                                            .collect()
                                    }),
                                )
                                .size_full()
                                .track_scroll(&popup.scroll),
                            )
                        }),
                ),
            );
        Some(
            div()
                .absolute()
                .size_full()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(Self::dismiss_refactor_gen_list),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(Self::dismiss_refactor_gen_list),
                )
                .child(AnchoredLayer {
                    anchor,
                    area,
                    prefer: Side::Below,
                    gap: s.metric.anchored_gap,
                    margin: s.space.step_2,
                    bounds: self.refactor_gen.list_bounds.clone(),
                    child: panel.into_any_element(),
                })
                .into_any_element(),
        )
    }

    fn dismiss_refactor_gen_list(
        &mut self,
        _: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        self.close_popup(window, cx);
    }

    fn refactor_gen_row(
        &self,
        row: usize,
        mnemonic: fn(usize) -> Option<char>,
        accept: fn(&mut Foundation, usize, &mut Window, &mut Context<Foundation>),
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let a = cx.global::<ThemeAdapter>();
        let s = &a.scales;
        let c = &a.theme.color;
        let state = &self.popup.as_ref().unwrap().state;
        let matched = &state.filtered[row];
        let index = matched.index;
        let item = &state.items[index];
        div()
            .id(("refactor-gen-row", index))
            .debug_selector(move || format!("refactor-gen-row-{index}"))
            .w_full()
            .h(length(s.metric.picker_row_height))
            .px(length(s.metric.menu_row_padding_x))
            .rounded(length(s.radius.sm))
            .flex()
            .items_center()
            .text_size(length(s.typography.ui_sm.size))
            .text_color(color(if item.enabled {
                c.text_primary
            } else {
                c.text_disabled
            }))
            .when(state.selected == Some(row), |el| {
                el.bg(color(c.fill_selected))
            })
            .when(item.enabled && state.selected != Some(row), |el| {
                el.hover(|el| el.bg(color(c.fill_hover)))
            })
            .when_some(mnemonic(index), |el, digit| {
                el.child(
                    div()
                        .w(length(s.metric.refactor_gen_popup_mnemonic_width))
                        .flex_shrink_0()
                        .text_color(color(c.text_muted))
                        .child(digit.to_string()),
                )
            })
            .child(
                div()
                    .min_w(length(s.space.step_0))
                    .text_ellipsis()
                    .child(highlight(
                        &item.text,
                        &matched.matched.positions,
                        item.enabled,
                        a,
                    )),
            )
            .when(item.enabled, |el| {
                el.on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    if this.input_composition().is_none() {
                        accept(this, index, window, cx);
                    }
                }))
            })
    }
}
