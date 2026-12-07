//! The toolbar shares the existing titlebar row and the common menu/tooltip hosts.
use crate::{
    actions,
    foundation::{Foundation, navigation_button},
    state::{
        actions::ActionId,
        label::single_line,
        theme::TypeStyle,
        toolbar::{ADD_CONFIGURATION, CONTROLS, HeaderWidths, Title, Widget, WidgetWidth},
        tooltip::{Content, Rect},
    },
    theme_adapter::{ThemeAdapter, color, length, weight},
};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};

fn toolbar_owner(window: &Window, cx: &App) -> Option<Entity<Foundation>> {
    window.root::<Foundation>().flatten().or_else(|| {
        let root = window.root::<gpui_component::Root>().flatten()?;
        root.read(cx).view().clone().downcast::<Foundation>().ok()
    })
}

fn run_selector_text(text: StyledText, a: &ThemeAdapter) -> Div {
    let s = &a.scales;
    let style = &s.typography.ui_md_medium;
    div()
        .min_w(length(s.space.step_0))
        .flex_1()
        .truncate()
        .text_size(length(style.size))
        .line_height(length(style.line))
        .font_weight(weight(style))
        .child(text)
}

pub(crate) fn project_label(text: StyledText, a: &ThemeAdapter) -> Div {
    let s = &a.scales;
    div()
        .min_w(length(s.space.step_0))
        .truncate()
        .font_weight(weight(&s.typography.ui_md_strong))
        .debug_selector(|| "toolbar-project-label".into())
        .child(text)
}

impl Foundation {
    pub(crate) fn run_selector_label(&self) -> String {
        self.run_configs.selected().map_or_else(
            || ADD_CONFIGURATION.to_owned(),
            |entry| single_line(&entry.name),
        )
    }

    pub(crate) fn toolbar(&self, a: &ThemeAdapter, window: &Window) -> AnyElement {
        if self.view_mode.hides_chrome() {
            return div().into_any_element();
        }
        let s = &a.scales;
        let measure_style = |text: &str, style: &TypeStyle| -> f32 {
            window
                .text_system()
                .shape_line(
                    text.to_owned().into(),
                    length(style.size),
                    &[TextRun {
                        len: text.len(),
                        font: a.font(false, style, false),
                        color: color(a.theme.color.text_primary),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    }],
                    None,
                )
                .width
                .into()
        };
        let measure = |text: &str, strong: bool| {
            measure_style(
                text,
                if strong {
                    &s.typography.ui_md_strong
                } else {
                    &s.typography.ui_md
                },
            )
        };
        let folder = self
            .project_root
            .as_ref()
            .map(|root| {
                single_line(
                    &root
                        .file_name()
                        .unwrap_or(root.as_os_str())
                        .to_string_lossy(),
                )
            })
            .unwrap_or_default();
        let natural_project_width = (measure(&folder, true)
            + s.metric.menu_chevron_size
            + s.space.step_1_5
            + s.space.step_2 * 2.)
            .min(s.metric.toolbar_widget_max_width);
        let left_origin = s.space.step_8 * 2. + s.space.step_2 + s.border.hairline;
        let right_inset = s.space.step_3;
        let config_label = self.run_selector_label();
        let config_width = (measure_style(&config_label, &s.typography.ui_md_medium).ceil()
            + s.metric.menu_chevron_size
            + s.space.step_1_5
            + s.space.step_2 * 2.)
            .clamp(
                s.metric.toolbar_selector_min_width,
                s.metric.toolbar_selector_max_width,
            );
        let live_run = self.run_configs.selected().and_then(|configuration| {
            let identity = self.selected_run_identity(configuration);
            self.runs
                .model
                .entries()
                .iter()
                .find(|run| run.identity == identity && run.state.can_stop())
                .map(|run| run.id)
        });
        let branch = self.vcs_label();
        let mut widths = HeaderWidths::default();
        widths.set(
            Widget::Settings,
            WidgetWidth::fixed(s.metric.toolbar_button_width),
        );
        if !self.is_projectless_workbench() {
            for widget in [Widget::Back, Widget::Forward, Widget::Run, Widget::Debug] {
                widths.set(widget, WidgetWidth::fixed(s.metric.toolbar_button_width));
            }
            if live_run.is_some() {
                widths.set(
                    Widget::Stop,
                    WidgetWidth::fixed(s.metric.toolbar_button_width),
                );
            }
            widths.set(
                Widget::Selector,
                WidgetWidth::new(config_width, s.metric.toolbar_selector_min_width),
            );
        }
        if self.project_root.is_some() {
            widths.set(
                Widget::Project,
                WidgetWidth::new(natural_project_width, s.metric.toolbar_project_min_width),
            );
        }
        if let Some(label) = &branch {
            widths.set(
                Widget::Branch,
                WidgetWidth::new(
                    self.vcs_widget_width(label, &measure, s),
                    s.metric.toolbar_vcs_min_width,
                ),
            );
        }
        let width: f32 = window.viewport_size().width.into();
        let plan = widths.plan(
            width,
            left_origin,
            right_inset,
            s.space.step_0_5,
            s.space.step_6,
            s.metric.toolbar_button_width,
        );
        let project_width = plan.width(Widget::Project);
        let vcs_width = plan.width(Widget::Branch);
        if vcs_width == 0. {
            self.vcs.bounds.set(Rect::default());
        }
        if plan.width(Widget::Selector) == 0. {
            self.run_widget_bounds.set(Rect::default());
        }
        let title = if self.is_projectless_workbench() {
            Title {
                name: "Tempest".into(),
                ..Title::default()
            }
        } else {
            Title::for_path(
                self.project_root
                    .as_deref()
                    .unwrap_or(std::path::Path::new("")),
                self.documents.active().map(|doc| doc.path.as_path()),
            )
        }
        .fit(plan.title_budget, measure);
        let title_width = measure(&title.directory, false) + measure(&title.name, true);
        let project_bounds = self.project_widget_bounds.clone();
        let project = div()
            .id("toolbar-project")
            .debug_selector(|| "toolbar-project".into())
            .relative()
            .w(length(project_width))
            .h(length(s.metric.toolbar_widget_height))
            .flex_shrink_0()
            .px(length(s.space.step_2.min(project_width / 2.)))
            .overflow_hidden()
            .rounded(length(s.radius.sm))
            .flex()
            .items_center()
            .gap(length(s.space.step_1_5))
            .when(self.project_menu_target, |el| {
                el.bg(color(a.theme.color.fill_active))
            })
            .when(!self.project_menu_target, |el| {
                el.hover(|style| style.bg(color(a.theme.color.fill_hover)))
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, window, cx| window.dispatch_action(Box::new(actions::ProjectMenu), cx))
            .child(project_label(StyledText::new(folder), a))
            .child(
                svg()
                    .path("icons/chevron-down.svg")
                    .size(length(s.metric.menu_chevron_size))
                    .flex_shrink_0()
                    .text_color(color(a.theme.color.text_muted)),
            )
            .child(
                canvas(
                    move |b, _, _| {
                        project_bounds.set(Rect {
                            x: b.origin.x.into(),
                            y: b.origin.y.into(),
                            width: b.size.width.into(),
                            height: b.size.height.into(),
                        })
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top(length(s.space.step_0))
                .left(length(s.space.step_0))
                .size_full(),
            );
        let mut left = div()
            .absolute()
            .left(length(left_origin))
            .top(length(s.space.step_1))
            .h(length(s.metric.toolbar_widget_height))
            .flex()
            .items_center()
            .gap(length(plan.gap));
        let context = self.action_context();
        for (widget, action, target) in [
            (Widget::Back, ActionId::Back, "back"),
            (Widget::Forward, ActionId::Forward, "forward"),
        ] {
            let width = plan.width(widget);
            if width > 0. {
                left = left.child(
                    self.tooltips.anchor(
                        target,
                        Content::Action(action),
                        navigation_button(action, action.spec().enabled(&context, true), a)
                            .w(length(width))
                            .flex_shrink_0(),
                        a,
                    ),
                );
            }
        }
        if project_width > 0. {
            left = left.child(project);
        }
        if vcs_width > 0. {
            left = left.child(
                div()
                    .w(length(vcs_width))
                    .flex_shrink_0()
                    .child(self.vcs_widget(a, window)),
            );
        }
        let mut right = div()
            .absolute()
            .right(length(right_inset))
            .top(length(s.space.step_1))
            .h(length(s.metric.toolbar_widget_height))
            .flex()
            .items_center()
            .gap(length(plan.gap));
        for (widget, action) in [
            (Widget::Selector, ActionId::RunConfigurations),
            (Widget::Run, ActionId::RunSelected),
            (Widget::Debug, ActionId::DebugSelected),
            (Widget::Stop, ActionId::Stop),
            (Widget::Settings, ActionId::Settings),
        ] {
            let width = plan.width(widget);
            if width == 0. {
                continue;
            }
            let control = CONTROLS
                .iter()
                .find(|control| control.action == action)
                .expect("registered toolbar control");
            let handler = action != ActionId::RunConfigurations || self.can_edit_configurations();
            let run_action = match widget {
                Widget::Run => live_run.map(|id| (id, true)),
                Widget::Stop => live_run.map(|id| (id, false)),
                _ => None,
            };
            let enabled = match run_action {
                Some((_, false)) => !context.dialog_open,
                _ => action.spec().enabled(&context, handler),
            };
            let icon = if matches!(run_action, Some((_, true))) {
                Some("icons/refresh-cw.svg")
            } else {
                control.icon
            };
            let tint = if enabled {
                a.theme.color.text_secondary
            } else {
                a.theme.color.text_disabled
            };
            let mut button = div()
                .id(control.target)
                .debug_selector({
                    let target = control.target;
                    move || target.into()
                })
                .h(length(s.metric.toolbar_widget_height))
                .w(length(width))
                .overflow_hidden()
                .flex_shrink_0()
                .rounded(length(s.radius.sm))
                .flex()
                .items_center()
                .justify_center()
                .text_color(color(tint))
                .when(
                    action == ActionId::RunConfigurations && self.run_menu_target,
                    |el| el.bg(color(a.theme.color.fill_active)),
                )
                .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                    if enabled || event.click_count >= 2 {
                        cx.stop_propagation();
                    }
                })
                .when(enabled, |el| {
                    el.hover(|style| style.bg(color(a.theme.color.fill_hover)))
                        .active(|style| style.bg(color(a.theme.color.fill_active)))
                        .on_click(move |_, window, cx| {
                            if let Some((id, false)) = run_action {
                                if let Some(owner) = toolbar_owner(window, cx) {
                                    owner.update(cx, |this, cx| this.stop_run(id, cx));
                                }
                            } else {
                                window.dispatch_action(actions::action(action), cx);
                            }
                        })
                });
            button = if let Some(icon) = icon {
                button.child(
                    svg()
                        .path(icon)
                        .size(length(s.metric.icon_sm))
                        .text_color(color(tint)),
                )
            } else {
                let bounds = self.run_widget_bounds.clone();
                button
                    .relative()
                    .px(length(s.space.step_2))
                    .gap(length(s.space.step_1_5))
                    .child(
                        run_selector_text(StyledText::new(config_label.clone()), a)
                            .debug_selector(|| "toolbar-configuration-label".into()),
                    )
                    .child(
                        svg()
                            .path("icons/chevron-down.svg")
                            .size(length(s.metric.menu_chevron_size))
                            .flex_shrink_0()
                            .text_color(color(tint)),
                    )
                    .child(
                        canvas(
                            move |rect, _, _| {
                                bounds.set(Rect {
                                    x: rect.origin.x.into(),
                                    y: rect.origin.y.into(),
                                    width: rect.size.width.into(),
                                    height: rect.size.height.into(),
                                })
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset(length(s.space.step_0))
                        .size_full(),
                    )
            };
            let reason = if action == ActionId::DebugSelected {
                self.debug_disabled_reason()
            } else if action == ActionId::RunSelected && self.project_root.is_some() {
                if self.server_trust() != Some(true) {
                    Some(crate::npm_scripts::TRUST_NOTICE)
                } else {
                    self.run_config_error.map(|invalid| invalid.message())
                }
            } else {
                None
            };
            let tooltip = if let Some((_, rerun)) = run_action {
                let verb = if rerun { "Rerun" } else { "Stop" };
                Content::Text(format!("{verb} {config_label}"))
            } else {
                reason.map_or(Content::ToolbarAction(action), |message| {
                    Content::Text(message.into())
                })
            };
            right = right.child(self.tooltips.anchor(control.target, tooltip, button, a));
        }
        if plan.overflow_width > 0. {
            let rows = crate::state::toolbar::overflow_rows(
                &plan.overflow,
                &context,
                branch.as_deref(),
                self.vcs_widget_clickable(),
                &config_label,
                self.can_edit_configurations(),
                self.debug_disabled_reason(),
            );
            let bounds = Rc::new(Cell::new(Rect::default()));
            let anchor = bounds.clone();
            let branch_anchor = plan
                .overflow
                .contains(&Widget::Branch)
                .then(|| self.vcs.bounds.clone());
            let selector_anchor = plan
                .overflow
                .contains(&Widget::Selector)
                .then(|| self.run_widget_bounds.clone());
            right = right.child(
                div()
                    .id("toolbar-overflow")
                    .debug_selector(|| "toolbar-overflow".into())
                    .relative()
                    .w(length(plan.overflow_width))
                    .h(length(s.metric.toolbar_widget_height))
                    .flex_shrink_0()
                    .overflow_hidden()
                    .rounded(length(s.radius.sm))
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|style| style.bg(color(a.theme.color.fill_hover)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, window, cx| {
                        if let Some(owner) = toolbar_owner(window, cx) {
                            owner.update(cx, |this, cx| {
                                this.toggle_toolbar_overflow(&rows, anchor.get(), cx)
                            });
                        }
                    })
                    .child(
                        svg()
                            .path("icons/ellipsis.svg")
                            .size(length(s.metric.icon_sm))
                            .text_color(color(a.theme.color.text_secondary)),
                    )
                    .child(
                        canvas(
                            move |rect, _, _| {
                                let rect = Rect {
                                    x: rect.origin.x.into(),
                                    y: rect.origin.y.into(),
                                    width: rect.size.width.into(),
                                    height: rect.size.height.into(),
                                };
                                bounds.set(rect);
                                if let Some(bounds) = branch_anchor {
                                    bounds.set(rect);
                                }
                                if let Some(bounds) = selector_anchor {
                                    bounds.set(rect);
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset(length(s.space.step_0))
                        .size_full(),
                    ),
            );
        }
        div()
            .id("titlebar")
            .debug_selector(|| "titlebar".into())
            .relative()
            .flex_shrink_0()
            .h(length(s.metric.titlebar_height))
            .border_b(length(s.border.hairline))
            .border_color(color(a.theme.color.border_subtle))
            .on_mouse_down(MouseButton::Left, |event, window, cx| {
                if event.click_count == 2 {
                    actions::WindowOperation::TitlebarDoubleClick.defer(window, cx);
                }
            })
            .child(left)
            .child(right)
            .when(title_width > 0., |el| {
                el.child(
                    div()
                        .id("toolbar-title")
                        .debug_selector(|| "toolbar-title".into())
                        .absolute()
                        .left(length((width - title_width) / 2.))
                        .top(length(s.space.step_1))
                        .h(length(s.metric.toolbar_widget_height))
                        .w(length(title_width))
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .text_color(color(a.theme.color.text_muted))
                                .child(title.directory),
                        )
                        .child(
                            div()
                                .font_weight(weight(&s.typography.ui_md_strong))
                                .text_color(color(a.theme.color.text_primary))
                                .child(title.name),
                        ),
                )
            })
            .into_any_element()
    }
    pub fn arrange_project_menu(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(10))
                    .await;
                let done = this.update(cx, |this, cx| {
                    if !this.document_scene_ready || this.project_widget_bounds.get().width <= 0. {
                        return false;
                    }
                    this.toggle_project_menu(cx);
                    if let Some(menu) = &mut this.menu {
                        menu.state.key("down");
                    }
                    cx.notify();
                    true
                });
                if !matches!(done, Ok(false)) {
                    break;
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        actions,
        foundation::Foundation,
        state::{actions::ActionId, theme::Appearance, toolbar::CONTROLS},
        theme_adapter::{ThemeAdapter, length},
    };
    use gpui::{
        Bounds, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point,
        TestAppContext, VisualTestContext, point,
    };
    use std::{cell::Cell, rc::Rc};
    fn init(cx: &mut TestAppContext) {
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            app.bind_keys(actions::key_bindings(app));
        });
    }

    #[gpui::test]
    fn double_clicking_empty_titlebar_space_requests_the_titlebar_action(cx: &mut TestAppContext) {
        init(cx);
        let requests = count_titlebar_requests(cx);
        let project_dir = tempfile::tempdir().unwrap();
        let root = project_dir.path().canonicalize().unwrap();
        let document = root.join("notes.txt");
        std::fs::write(&document, "notes").unwrap();
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.project_root = Some(root);
            view.open_document(document, cx);
            view
        });
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.simulate_resize(gpui::size(length(1200.), length(620.)));
        visual.run_until_parked();

        let project = visual.debug_bounds("toolbar-project").unwrap();
        let title = visual.debug_bounds("toolbar-title").unwrap();
        assert!(project.right() < title.left());
        let gap = gpui::point((project.right() + title.left()) / 2., title.center().y);
        visual.update(|window, cx| {
            assert!(
                !window.is_action_available(actions::action(ActionId::RunSelected).as_ref(), cx)
            );
            assert!(window.is_action_available(actions::action(ActionId::Settings).as_ref(), cx));
        });
        for (target, position, click_count, expected) in [
            ("empty title-bar gap", gap, 1, 0),
            ("empty title-bar gap", gap, 2, 1),
            ("toolbar-title", title.center(), 2, 1),
            (
                "toolbar-run",
                visual.debug_bounds("toolbar-run").unwrap().center(),
                2,
                0,
            ),
            (
                "toolbar-settings",
                visual.debug_bounds("toolbar-settings").unwrap().center(),
                2,
                0,
            ),
            ("toolbar-project", project.center(), 2, 0),
        ] {
            requests.set(0);
            visual.simulate_event(MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::default(),
                click_count,
                first_mouse: false,
            });
            visual.simulate_event(MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::default(),
                click_count,
            });
            visual.run_until_parked();
            assert_eq!(
                requests.get(),
                expected,
                "{target} with click count {click_count}"
            );
        }
    }

    #[gpui::test]
    fn the_welcome_header_shows_only_settings_and_the_title(cx: &mut TestAppContext) {
        init(cx);
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.welcome = Some(crate::welcome::Welcome::new());
            view
        });
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        assert!(visual.debug_bounds("toolbar-settings").is_some());
        let title = visual.debug_bounds("toolbar-title").unwrap();
        let header = visual.debug_bounds("titlebar").unwrap();
        let hairline = visual.update(|_, cx| cx.global::<ThemeAdapter>().scales.border.hairline);
        assert!(f32::from(title.center().x - header.center().x).abs() <= hairline);
        for target in [
            "Back",
            "Forward",
            "toolbar-project",
            "toolbar-vcs",
            "toolbar-configurations",
            "toolbar-run",
            "toolbar-debug",
            "toolbar-overflow",
        ] {
            assert!(visual.debug_bounds(target).is_none(), "{target}");
        }
    }

    #[gpui::test]
    fn the_header_stays_on_one_line_at_every_width(cx: &mut TestAppContext) {
        use crate::theme_adapter::length;
        init(cx);
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.project_root = Some(std::path::PathBuf::from("a-long-project-name".repeat(8)));
            view
        });
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        let traffic_lights = visual.update(|_, cx| {
            let s = &cx.global::<ThemeAdapter>().scales;
            length(s.space.step_8 * 2. + s.space.step_2 + s.border.hairline)
        });
        for width in (320..=1440).step_by(20) {
            visual.simulate_resize(gpui::size(length(width as f32), length(620.)));
            visual.run_until_parked();
            let header = visual.debug_bounds("titlebar").unwrap();
            let project = visual.debug_bounds("toolbar-project").unwrap();
            let mut controls: Vec<_> = [
                "Back",
                "Forward",
                "toolbar-project",
                "toolbar-vcs",
                "toolbar-title",
                "toolbar-configurations",
                "toolbar-run",
                "toolbar-debug",
                "toolbar-settings",
                "toolbar-overflow",
            ]
            .into_iter()
            .filter_map(|target| visual.debug_bounds(target))
            .collect();
            controls.sort_by(|a, b| a.left().partial_cmp(&b.left()).unwrap());
            assert!(controls.first().unwrap().left() >= traffic_lights);
            for bounds in &controls {
                assert!(bounds.right() <= header.right());
                assert!(bounds.top() >= header.top() && bounds.bottom() <= header.bottom());
                assert!((f32::from(bounds.center().y - project.center().y)).abs() < 1.);
            }
            for pair in controls.windows(2) {
                assert!(pair[0].right() <= pair[1].left());
            }
            if width == 1440 {
                assert!(visual.debug_bounds("toolbar-overflow").is_none());
            }
            if width == 320 {
                assert!(visual.debug_bounds("toolbar-overflow").is_some());
            }
        }
    }

    #[gpui::test]
    fn the_overflow_menu_runs_the_collapsed_actions(cx: &mut TestAppContext) {
        use crate::theme_adapter::length;
        init(cx);
        let settings = tempfile::tempdir().unwrap();
        let settings_dir = settings.path().canonicalize().unwrap();
        let settings_path = settings_dir.join("settings.json");
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.project_root = Some(std::path::PathBuf::from("a-long-project-name".repeat(8)));
            view.config_directory = Some(settings_dir);
            view
        });
        let owner = window.root(cx).unwrap();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.simulate_resize(gpui::size(length(320.), length(620.)));
        visual.run_until_parked();
        let click_overflow = |visual: &mut VisualTestContext| {
            let at = visual.debug_bounds("toolbar-overflow").unwrap().center();
            visual.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
            visual.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
            visual.run_until_parked();
        };
        click_overflow(&mut visual);
        let actions = owner.read_with(&visual, |view, _| {
            view.menu.as_ref().unwrap().state.levels[0]
                .rows
                .iter()
                .filter_map(|row| row.action)
                .collect::<Vec<_>>()
        });
        assert!(actions.contains(&ActionId::Settings));
        visual.simulate_keystrokes("up enter");
        visual.run_until_parked();
        owner.read_with(&visual, |view, _| {
            assert_eq!(view.documents.active().unwrap().path, settings_path);
        });
    }

    #[gpui::test]
    fn clicking_debug_toolbar_starts_a_debug_launch(cx: &mut TestAppContext) {
        let fixture = crate::debug_tests::node_fixture(cx, true);
        let owner = fixture.view(cx);
        let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
        visual.run_until_parked();
        let at = visual.debug_bounds("toolbar-debug").unwrap().center();
        let modifiers = Modifiers::default();
        visual.simulate_mouse_down(at, MouseButton::Left, modifiers);
        visual.simulate_mouse_up(at, MouseButton::Left, modifiers);
        visual.run_until_parked();
        owner.read_with(&visual, |view, _| {
            use crate::state::debug::{DebugCommand, LaunchKind};
            let [DebugCommand::Launch(request)] = view.debug_commands() else {
                panic!("expected one launch, got {:?}", view.debug_commands());
            };
            assert_eq!(
                request.target,
                LaunchKind::Program(fixture.project.join("app.js"))
            );
        });
    }
    #[gpui::test]
    fn a_single_pointer_move_reveals_a_tooltip_after_a_frame(cx: &mut TestAppContext) {
        use gpui::{AppContext, point};
        init(cx);
        let mut owner = None;
        let window = cx.add_window(|window, cx| {
            let view = cx.new(|cx| {
                let mut view = Foundation::new(window, cx);
                view.tooltips = crate::tooltip::TooltipHost::new(0.);
                view
            });
            owner = Some(view.clone());
            gpui_component::Root::new(view, window, cx)
        });
        let owner = owner.unwrap();
        cx.run_until_parked();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        for _ in 0..4 {
            for target in [
                "toolbar-run",
                "toolbar-debug",
                "toolbar-settings",
                "stripe-run",
                "stripe-problems",
            ] {
                let idle = visual.update(|window, _| {
                    let size = window.viewport_size();
                    point(size.width / 2., size.height / 2.)
                });
                visual.simulate_mouse_move(idle, None, Modifiers::default());
                visual.run_until_parked();
                let bounds = visual.debug_bounds(target).unwrap();
                visual.simulate_mouse_move(bounds.center(), None, Modifiers::default());
                visual.run_until_parked();
                assert!(
                    visual.debug_bounds("tooltip-panel").is_some(),
                    "one move onto {target}"
                );
                owner.update(&mut visual, |_, cx| cx.notify());
                visual.run_until_parked();
                assert!(
                    visual.debug_bounds("tooltip-panel").is_some(),
                    "redraw keeps {target} hovered"
                );
            }
        }
    }
    #[gpui::test]
    fn toolbar_tooltips_use_toolbar_labels_without_tool_window_shortcuts(cx: &mut TestAppContext) {
        init(cx);
        let window = cx.add_window(|window, cx| Foundation::new(window, cx));
        let shell = window.root(cx).unwrap();
        cx.run_until_parked();
        for (target, expected) in [
            ("toolbar-run", vec!["Run Configuration (⇧F10)"]),
            ("toolbar-configurations", vec!["Run configurations (⌃⌥R)"]),
            ("toolbar-debug", vec!["Debug Configuration (⇧F9)"]),
            ("toolbar-settings", vec!["Settings (⌘,)"]),
        ] {
            shell.read_with(cx, |shell, _| {
                let content = shell.tooltips.content_for(target).unwrap();
                assert_eq!(content.lines(), expected);
            });
        }
        assert_eq!(ActionId::Run.spec().tooltip_lines()[0], "Run (⌘4)");
        assert_eq!(ActionId::Debug.spec().tooltip_lines()[0], "Debug (⌘5)");
    }
    #[gpui::test]
    fn project_widget_opens_the_shared_menu_and_copy_path_uses_the_project_root(
        cx: &mut TestAppContext,
    ) {
        let temp = tempfile::Builder::new()
            .prefix("Dự án thử ")
            .tempdir()
            .unwrap();
        init(cx);
        let root = temp.path().canonicalize().unwrap();
        let window = cx.add_window(|window, cx| {
            let mut shell = Foundation::new(window, cx);
            shell.open_project(root.clone(), cx);
            shell
        });
        let shell = window.root(cx).unwrap();
        cx.run_until_parked();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        let widget = visual.debug_bounds("toolbar-project").unwrap();
        visual.simulate_mouse_down(widget.center(), MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_up(widget.center(), MouseButton::Left, Modifiers::default());
        visual.run_until_parked();
        assert!(visual.debug_bounds("menu-panel-0").is_some());
        shell.read_with(&visual, |shell, _| {
            assert!(shell.project_menu_target);
            assert!(shell.menu_target.is_none());
        });
        visual.simulate_keystrokes("up enter");
        visual.run_until_parked();
        visual.update(|_, cx| {
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().unwrap(),
                root.to_string_lossy()
            )
        });
        shell.read_with(&visual, |shell, _| assert!(!shell.project_menu_target));
        visual.simulate_mouse_down(widget.center(), MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_up(widget.center(), MouseButton::Left, Modifiers::default());
        visual.run_until_parked();
        visual.update(|window, cx| window.dispatch_action(Box::new(actions::About), cx));
        visual.run_until_parked();
        shell.read_with(&visual, |shell, _| {
            assert!(shell.dialog.is_some());
            assert!(
                shell.menu.is_none(),
                "a modal must close the project popup before taking keyboard input"
            );
        });
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        shell.read_with(&visual, |shell, _| assert!(shell.dialog.is_none()));
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn the_run_selector_label_is_one_line_at_toolbar_metrics() {
        use crate::state::{run_configs::Selection, toolbar::ADD_CONFIGURATION};
        use crate::theme_adapter::length;
        use gpui::{AvailableSpace, Styled, StyledText};

        // The default test text system uses fixed-width synthetic glyphs.
        let mut cx = TestAppContext::build_with_text_system(
            gpui::TestDispatcher::new(0),
            None,
            std::sync::Arc::new(gpui_apple::AppleTextSystem::new()),
        );
        let cx = &mut cx;
        init(cx);
        let window = cx.add_window(|window, cx| Foundation::new(window, cx));
        let shell = window.root(cx).unwrap();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.simulate_scale_factor_change(1.);
        visual.simulate_window_resize(window.into(), gpui::size(length(1440.), length(900.)));
        let long = "Cấu hình kiểm thử rất dài cho nút chọn ".repeat(8);
        let (line, min_width, max_width) = visual.update(|_, cx| {
            let s = &cx.global::<ThemeAdapter>().scales;
            (
                length(s.typography.ui_md.line),
                length(s.metric.toolbar_selector_min_width),
                length(s.metric.toolbar_selector_max_width),
            )
        });
        let mut heights = Vec::new();
        let mut displayed = Vec::new();
        for name in [Some("dev"), None, Some(long.as_str())] {
            shell.update(&mut visual, |view, cx| {
                view.run_configs.saved = name
                    .map(|name| tempest_run::RunConfiguration {
                        name: name.to_owned(),
                        target: tempest_run::Target::Command {
                            cwd: std::path::PathBuf::new(),
                            line: "exit 0".into(),
                        },
                    })
                    .into_iter()
                    .collect();
                view.run_configs.selected = name.map(|_| Selection::Saved(0));
                cx.notify();
            });
            visual.run_until_parked();
            let label = visual.debug_bounds("toolbar-configuration-label").unwrap();
            let chip = visual.debug_bounds("toolbar-configurations").unwrap();
            heights.push(label.size.height);
            assert!(label.left() >= chip.left() && label.right() <= chip.right());
            assert!((min_width..=max_width).contains(&chip.size.width));
            if name == Some(long.as_str()) {
                assert_eq!(chip.size.width, max_width);
                assert!(label.size.width < max_width);
            }
            let text = StyledText::new(name.unwrap_or(ADD_CONFIGURATION).to_owned());
            let layout = text.layout().clone();
            visual.draw(
                label.origin,
                label.size.map(AvailableSpace::Definite),
                |_, app| {
                    let a = app.global::<ThemeAdapter>();
                    super::run_selector_text(text, a)
                        .w(label.size.width)
                        .font_family(a.ui_family())
                },
            );
            displayed.push(layout.text());
        }
        assert_eq!(
            heights,
            vec![line; 3],
            "label heights for dev, {ADD_CONFIGURATION}, and a long name"
        );
        assert_eq!(displayed[0], "dev");
        assert_eq!(displayed[1], ADD_CONFIGURATION);
        let prefix = displayed[2].strip_suffix('…').unwrap();
        assert!(!prefix.is_empty() && prefix.len() < long.len() && long.starts_with(prefix));
    }

    #[gpui::test]
    fn the_title_keeps_its_budget_beside_a_long_selector(cx: &mut TestAppContext) {
        let temp = tempfile::Builder::new()
            .prefix("Dự án thử có tên thư mục rất dài ")
            .tempdir()
            .unwrap();
        let root = temp.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("src/session")).unwrap();
        std::fs::write(root.join("src/session/store.ts"), "a").unwrap();
        tempest_run::save_configurations(
            &root,
            &[tempest_run::RunConfiguration {
                name: "Cấu hình kiểm thử rất dài cho nút chọn ".repeat(8),
                target: tempest_run::Target::Command {
                    cwd: root.clone(),
                    line: "exit 0".into(),
                },
            }],
        )
        .unwrap();
        cx.executor().allow_parking();
        init(cx);
        let window = cx.add_window(|window, cx| {
            let mut shell = Foundation::new(window, cx);
            shell.open_project(root.clone(), cx);
            shell.open_document(root.join("src/session/store.ts"), cx);
            shell
        });
        cx.run_until_parked();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        let title = visual.debug_bounds("toolbar-title").unwrap();
        let viewport = visual.update(|w, _| w.viewport_size());
        assert!((f32::from(title.center().x) - f32::from(viewport.width) / 2.).abs() < 1.);
        let project = visual.debug_bounds("toolbar-project").unwrap();
        let config = visual.debug_bounds("toolbar-configurations").unwrap();
        assert!(f32::from(title.left() - project.right()) >= 24.);
        assert!(f32::from(config.left() - title.right()) >= 24.);
        for control in CONTROLS
            .iter()
            .filter(|control| control.action != ActionId::Stop)
        {
            let bounds = visual.debug_bounds(control.target).unwrap();
            assert!((f32::from(bounds.center().y) - f32::from(project.center().y)).abs() < 1.);
            visual.update(|window, cx| {
                assert_eq!(
                    window.is_action_available(actions::action(control.action).as_ref(), cx),
                    matches!(
                        control.action,
                        ActionId::Settings | ActionId::RunConfigurations
                    )
                )
            });
        }
        visual.update(|window, cx| {
            assert!(window.is_action_available(actions::action(ActionId::ProjectMenu).as_ref(), cx))
        });
        visual.simulate_window_resize(
            window.into(),
            gpui::size(
                crate::theme_adapter::length(800.),
                crate::theme_adapter::length(600.),
            ),
        );
        visual.run_until_parked();
        let title = visual.debug_bounds("toolbar-title").unwrap();
        let project = visual.debug_bounds("toolbar-project").unwrap();
        let config = visual.debug_bounds("toolbar-configurations").unwrap();
        assert!((f32::from(title.center().x) - 400.).abs() < 1.);
        assert!(f32::from(title.left() - project.right()) >= 24.);
        assert!(f32::from(config.left() - title.right()) >= 24.);
        visual.simulate_window_resize(
            window.into(),
            gpui::size(
                crate::theme_adapter::length(600.),
                crate::theme_adapter::length(600.),
            ),
        );
        visual.run_until_parked();
        assert!(visual.debug_bounds("toolbar-title").is_none());
        let project = visual.debug_bounds("toolbar-project").unwrap();
        let config = visual.debug_bounds("toolbar-configurations").unwrap();
        assert!(
            project.right() < config.left(),
            "a long project name must shrink before it reaches the right widgets"
        );
    }

    fn count_titlebar_requests(cx: &mut TestAppContext) -> Rc<Cell<usize>> {
        let requests = Rc::new(Cell::new(0));
        cx.update(|cx| {
            let requests = requests.clone();
            cx.set_global(actions::ObserveWindowOperation(Box::new(
                move |operation, _| {
                    assert_eq!(operation, actions::WindowOperation::TitlebarDoubleClick);
                    requests.set(requests.get() + 1);
                },
            )));
        });
        requests
    }

    fn press(visual: &mut VisualTestContext, position: Point<Pixels>, click_count: usize) {
        visual.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count,
            first_mouse: false,
        });
        visual.simulate_event(MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count,
        });
    }

    /// AppKit delivers a double click as a first press counted 1 and a second press counted 2.
    fn titlebar_requests(
        visual: &mut VisualTestContext,
        requests: &Rc<Cell<usize>>,
        at: Point<Pixels>,
        double: bool,
    ) -> usize {
        requests.set(0);
        press(visual, at, 1);
        if double {
            press(visual, at, 2);
        }
        visual.run_until_parked();
        requests.get()
    }

    fn dismiss_popups(visual: &mut VisualTestContext, owner: &gpui::Entity<Foundation>) {
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        // A dismissed menu stays mounted until its close animation timer fires.
        visual
            .executor()
            .advance_clock(std::time::Duration::from_secs(1));
        visual.run_until_parked();
        owner.read_with(visual, |view, _| {
            assert!(view.menu.is_none(), "menu still open");
            assert!(view.dialog.is_none(), "dialog still open");
            assert!(view.popup.is_none(), "popup still open");
        });
    }

    const WIDE_PROJECT_TITLEBAR: [&str; 8] = [
        "Back",
        "Forward",
        "toolbar-project",
        "toolbar-title",
        "toolbar-configurations",
        "toolbar-run",
        "toolbar-debug",
        "toolbar-settings",
    ];

    /// Every empty point and the path text request the title-bar action on a double click
    /// only; a single click there, or a double click below the title bar, requests nothing.
    fn assert_empty_titlebar_regions(
        visual: &mut VisualTestContext,
        requests: &Rc<Cell<usize>>,
        targets: impl IntoIterator<Item = &'static str>,
    ) {
        let header = visual.debug_bounds("titlebar").unwrap();
        let mut occupied: Vec<(&str, Bounds<Pixels>)> = targets
            .into_iter()
            .map(|target| (target, visual.debug_bounds(target).expect(target)))
            .collect();
        occupied.sort_by(|a, b| a.1.left().partial_cmp(&b.1.left()).unwrap());
        let (first, first_bounds) = occupied[0];
        let (last, last_bounds) = occupied[occupied.len() - 1];
        let row = first_bounds.center().y;
        let one = length(1.);
        let left_inset = header.left()
            + visual.update(|_, cx| {
                let s = &cx.global::<ThemeAdapter>().scales;
                length(s.space.step_8 * 2. + s.space.step_2 + s.border.hairline - 2.)
            });
        assert!(left_inset > header.left() && left_inset < first_bounds.left());
        assert!(header.right() - last_bounds.right() > one);
        assert!(header.bottom() - first_bounds.bottom() > one);
        let mut points = vec![
            (
                format!("left inset right of the traffic lights, before {first}"),
                point(left_inset, row),
            ),
            (
                format!("right inset after {last}"),
                point((last_bounds.right() + header.right()) / 2., row),
            ),
            (
                format!("strip below {first}"),
                point(
                    first_bounds.center().x,
                    (first_bounds.bottom() + header.bottom()) / 2.,
                ),
            ),
        ];
        if let Some((_, title)) = occupied
            .iter()
            .find(|(target, _)| *target == "toolbar-title")
        {
            points.push(("path text".into(), title.center()));
        }
        for pair in occupied.windows(2) {
            let ((before, a), (after, b)) = (pair[0], pair[1]);
            if b.left() - a.right() > one {
                points.push((
                    format!("gap between {before} and {after}"),
                    point((a.right() + b.left()) / 2., row),
                ));
            }
        }
        for (name, at) in &points {
            assert_eq!(
                titlebar_requests(visual, requests, *at, false),
                0,
                "single click on {name}"
            );
            assert_eq!(
                titlebar_requests(visual, requests, *at, true),
                1,
                "double click on {name}"
            );
        }
        let header = visual.debug_bounds("titlebar").unwrap();
        let below = point(header.center().x, header.bottom() + length(4.));
        assert_eq!(
            titlebar_requests(visual, requests, below, true),
            0,
            "double click just below the title bar"
        );
    }

    fn center_of(visual: &mut VisualTestContext, target: &'static str) -> Point<Pixels> {
        visual.debug_bounds(target).expect(target).center()
    }

    fn assert_unavailable(visual: &mut VisualTestContext, ids: &[ActionId]) {
        visual.update(|window, cx| {
            for id in ids {
                assert!(
                    !window.is_action_available(actions::action(*id).as_ref(), cx),
                    "{id:?} must be disabled"
                );
            }
        });
    }

    fn assert_available(visual: &mut VisualTestContext, ids: &[ActionId]) {
        visual.update(|window, cx| {
            for id in ids {
                assert!(
                    window.is_action_available(actions::action(*id).as_ref(), cx),
                    "{id:?} must be enabled"
                );
            }
        });
    }

    #[gpui::test]
    fn titlebar_double_click_operates_on_the_clicked_window(cx: &mut TestAppContext) {
        init(cx);
        let project = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let document = root.join("notes.txt");
        std::fs::write(&document, "notes").unwrap();
        let clicked = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.project_root = Some(root);
            view.open_document(document, cx);
            view
        });
        let other = cx.add_window(Foundation::new);
        let other_id = gpui::AnyWindowHandle::from(other).window_id();
        other
            .update(cx, |_, window, _| window.activate_window())
            .unwrap();
        let operated_on = Rc::new(Cell::new(None));
        cx.update(|cx| {
            assert_eq!(cx.active_window().unwrap().window_id(), other_id);
            let operated_on = operated_on.clone();
            cx.set_global(actions::ObserveWindowOperation(Box::new(
                move |operation, window| {
                    assert_eq!(operation, actions::WindowOperation::TitlebarDoubleClick);
                    assert!(operated_on.replace(Some(window.window_id())).is_none());
                },
            )));
        });
        let mut visual = VisualTestContext::from_window(clicked.into(), cx);
        visual.simulate_resize(gpui::size(length(1200.), length(620.)));
        visual.run_until_parked();

        let project = visual.debug_bounds("toolbar-project").unwrap();
        let title = visual.debug_bounds("toolbar-title").unwrap();
        assert!(project.right() < title.left());
        let at = point((project.right() + title.left()) / 2., title.center().y);
        press(&mut visual, at, 1);
        assert_eq!(operated_on.get(), None);
        press(&mut visual, at, 2);
        visual.run_until_parked();
        assert_eq!(
            operated_on.get(),
            Some(gpui::AnyWindowHandle::from(clicked).window_id())
        );
        cx.read(|cx| assert_eq!(cx.active_window().unwrap().window_id(), other_id));
    }

    #[gpui::test]
    fn window_menu_and_keymap_operations_reach_the_dispatched_window(cx: &mut TestAppContext) {
        use actions::{Minimize, WindowOperation, Zoom};
        init(cx);
        let window = cx.add_window(Foundation::new);
        let other = cx.add_window(Foundation::new);
        let id = gpui::AnyWindowHandle::from(window).window_id();
        let calls = Rc::new(std::cell::RefCell::new(Vec::new()));
        window
            .update(cx, |_, window, _| window.activate_window())
            .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            let calls = calls.clone();
            cx.set_global(actions::ObserveWindowOperation(Box::new(
                move |operation, window| {
                    calls.borrow_mut().push((operation, window.window_id()));
                },
            )));
            cx.bind_keys([gpui::KeyBinding::new("cmd-m", Minimize, None)]);
            assert!(cx.is_action_available(&Zoom));
            assert!(cx.is_action_available(&Minimize));
            cx.dispatch_action(&Zoom);
            cx.dispatch_action(&Minimize);
        });
        other
            .update(cx, |_, window, _| window.activate_window())
            .unwrap();
        cx.simulate_keystrokes(window.into(), "cmd-m");
        assert_eq!(
            *calls.borrow(),
            [
                (WindowOperation::Zoom, id),
                (WindowOperation::Minimize, id),
                (WindowOperation::Minimize, id)
            ]
        );
    }

    #[gpui::test]
    fn disabled_titlebar_controls_swallow_double_clicks_that_empty_space_turns_into_the_action(
        cx: &mut TestAppContext,
    ) {
        use crate::state::git::{Off, Repo};
        init(cx);
        let requests = count_titlebar_requests(cx);
        let project_dir = tempfile::tempdir().unwrap();
        let root = project_dir.path().canonicalize().unwrap();
        let document = root.join("notes.txt");
        std::fs::write(&document, "notes").unwrap();
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.tooltips = crate::tooltip::TooltipHost::new(0.);
            view.project_root = Some(root);
            view.git.state.repo = Repo::Off(Off::GitNotFound);
            view.open_document(document.clone(), cx);
            view
        });
        let owner = window.root(cx).unwrap();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.simulate_resize(gpui::size(length(1200.), length(620.)));
        visual.run_until_parked();
        assert_unavailable(
            &mut visual,
            &[
                ActionId::Back,
                ActionId::Forward,
                ActionId::RunConfigurations,
                ActionId::RunSelected,
                ActionId::DebugSelected,
            ],
        );
        owner.read_with(&visual, |view, _| assert!(!view.vcs_widget_clickable()));

        let debug = center_of(&mut visual, "toolbar-debug");
        visual.simulate_mouse_move(debug, None, Modifiers::default());
        visual.run_until_parked();
        assert!(owner.read_with(&visual, |view, _| view.tooltip_visible()));
        assert_eq!(titlebar_requests(&mut visual, &requests, debug, false), 0);
        assert!(
            !owner.read_with(&visual, |view, _| view.tooltip_visible()),
            "a single click on disabled Debug must reach the tooltip dismissal handler"
        );

        assert_empty_titlebar_regions(
            &mut visual,
            &requests,
            WIDE_PROJECT_TITLEBAR.into_iter().chain(["toolbar-vcs"]),
        );
        for target in [
            "Back",
            "Forward",
            "toolbar-vcs",
            "toolbar-configurations",
            "toolbar-run",
            "toolbar-debug",
        ] {
            let at = center_of(&mut visual, target);
            for double in [false, true] {
                assert_eq!(
                    titlebar_requests(&mut visual, &requests, at, double),
                    0,
                    "disabled {target}, double click {double}"
                );
            }
            owner.read_with(&visual, |view, _| {
                assert_eq!(view.documents.active().unwrap().path, document);
                assert!(view.menu.is_none() && view.dialog.is_none() && view.popup.is_none());
                assert!(view.runs.model.entries().is_empty());
                assert!(view.debug_commands().is_empty());
            });
        }
    }

    #[gpui::test]
    fn enabled_navigation_project_vcs_and_settings_keep_their_click_without_the_titlebar_action(
        cx: &mut TestAppContext,
    ) {
        use crate::state::{
            dialog::Choice,
            git::{Off, Repo},
            navigation::Location,
        };
        init(cx);
        let requests = count_titlebar_requests(cx);
        let project_dir = tempfile::tempdir().unwrap();
        let root = project_dir.path().canonicalize().unwrap();
        let (first, second) = (root.join("a.txt"), root.join("b.txt"));
        std::fs::write(&first, "first").unwrap();
        std::fs::write(&second, "second").unwrap();
        let settings = tempfile::tempdir().unwrap();
        let settings_dir = settings.path().canonicalize().unwrap();
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.project_root = Some(root.clone());
            view.config_directory = Some(settings_dir.clone());
            view.begin_git_trust(settings_dir.join("trust"));
            view.git.state.repo = Repo::Off(Off::UntrustedWorktree(root.clone()));
            view.open_document(first.clone(), cx);
            view
        });
        let owner = window.root(cx).unwrap();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        owner.update(&mut visual, |view, cx| {
            let origin = Location::active(&view.documents).unwrap();
            let opened = tempest_project::open_file(second.clone()).unwrap();
            let key = opened.disk.key().clone();
            let id = view
                .documents
                .activate_navigation(&key, Some(opened))
                .unwrap();
            view.history.jumped(origin, Location { key, byte: 0 });
            view.place_navigation(id, 0, cx);
        });
        visual.simulate_resize(gpui::size(length(1200.), length(620.)));
        visual.run_until_parked();
        assert_available(&mut visual, &[ActionId::Back, ActionId::Settings]);
        owner.read_with(&visual, |view, _| assert!(view.vcs_widget_clickable()));

        assert_empty_titlebar_regions(
            &mut visual,
            &requests,
            WIDE_PROJECT_TITLEBAR.into_iter().chain(["toolbar-vcs"]),
        );
        let active = |visual: &mut VisualTestContext| {
            owner.read_with(visual, |view, _| {
                view.documents.active().unwrap().path.clone()
            })
        };
        let at = center_of(&mut visual, "Back");
        assert_eq!(titlebar_requests(&mut visual, &requests, at, false), 0);
        assert_eq!(active(&mut visual), first, "Back still navigates");
        assert_available(&mut visual, &[ActionId::Forward]);
        let at = center_of(&mut visual, "Forward");
        assert_eq!(titlebar_requests(&mut visual, &requests, at, false), 0);
        assert_eq!(active(&mut visual), second, "Forward still navigates");
        let at = center_of(&mut visual, "toolbar-project");
        assert_eq!(titlebar_requests(&mut visual, &requests, at, false), 0);
        owner.read_with(&visual, |view, _| {
            assert!(view.project_menu_target && view.menu.is_some())
        });
        dismiss_popups(&mut visual, &owner);
        let at = center_of(&mut visual, "toolbar-vcs");
        assert_eq!(titlebar_requests(&mut visual, &requests, at, false), 0);
        owner.read_with(&visual, |view, _| {
            assert!(
                view.dialog.is_some(),
                "the VCS widget asks to trust the repository"
            )
        });
        // The trust dialog has no Escape binding; answer it and re-arm the untrusted repository.
        let answer_trust = |visual: &mut VisualTestContext| {
            owner.update(visual, |view, cx| {
                view.respond_dialog(Choice::DontTrustRepository, cx);
                view.git.state.repo = Repo::Off(Off::UntrustedWorktree(root.clone()));
                cx.notify();
            });
            visual.run_until_parked();
        };
        answer_trust(&mut visual);
        dismiss_popups(&mut visual, &owner);

        for (target, action, expected) in [
            ("Back", ActionId::Back, &first),
            ("Forward", ActionId::Forward, &second),
        ] {
            assert_available(&mut visual, &[action]);
            let at = center_of(&mut visual, target);
            assert_eq!(
                titlebar_requests(&mut visual, &requests, at, true),
                0,
                "double click on enabled {target}"
            );
            assert_eq!(&active(&mut visual), expected);
        }
        let at = center_of(&mut visual, "toolbar-project");
        assert_eq!(titlebar_requests(&mut visual, &requests, at, true), 0);
        owner.read_with(&visual, |view, _| {
            assert!(view.project_menu_target && view.menu.is_some())
        });
        dismiss_popups(&mut visual, &owner);
        let at = center_of(&mut visual, "toolbar-vcs");
        assert_eq!(
            titlebar_requests(&mut visual, &requests, at, true),
            0,
            "double click on enabled toolbar-vcs"
        );
        owner.read_with(&visual, |view, _| assert!(view.dialog.is_some()));
        answer_trust(&mut visual);
        dismiss_popups(&mut visual, &owner);

        let at = center_of(&mut visual, "toolbar-settings");
        assert_eq!(titlebar_requests(&mut visual, &requests, at, true), 0);
        assert_eq!(active(&mut visual), settings_dir.join("settings.json"));
        let at = center_of(&mut visual, "toolbar-settings");
        assert_eq!(titlebar_requests(&mut visual, &requests, at, false), 0);
        assert_eq!(active(&mut visual), settings_dir.join("settings.json"));
    }

    #[gpui::test]
    fn run_and_stop_keep_their_click_without_the_titlebar_action(cx: &mut TestAppContext) {
        use crate::run_tests::{Fixture, JOB, wait};
        let f = Fixture::new(cx, true);
        let requests = count_titlebar_requests(cx);
        f.manager(JOB);
        let document = f.project.join("notes.txt");
        std::fs::write(&document, "notes").unwrap();
        f.view(cx).update(cx, |view, cx| {
            view.open_document(document, cx);
            view.run_configs.record_script(tempest_run::Target::Script {
                package_dir: f.project.clone(),
                script: "build".into(),
            });
            view.recheck_run_selection();
            cx.notify();
        });
        let mut visual = VisualTestContext::from_window(f.window.into(), cx);
        visual.simulate_resize(gpui::size(length(1200.), length(620.)));
        visual.run_until_parked();
        assert_available(
            &mut visual,
            &[ActionId::RunSelected, ActionId::RunConfigurations],
        );
        assert!(visual.debug_bounds("toolbar-stop").is_none());
        assert_empty_titlebar_regions(&mut visual, &requests, WIDE_PROJECT_TITLEBAR);

        let at = center_of(&mut visual, "toolbar-run");
        assert_eq!(titlebar_requests(&mut visual, &requests, at, false), 0);
        let first = f.wait_for_job("build", 0, cx);
        visual.run_until_parked();
        assert!(visual.debug_bounds("toolbar-stop").is_some());
        assert_empty_titlebar_regions(
            &mut visual,
            &requests,
            WIDE_PROJECT_TITLEBAR.into_iter().chain(["toolbar-stop"]),
        );
        let at = center_of(&mut visual, "toolbar-stop");
        assert_eq!(titlebar_requests(&mut visual, &requests, at, false), 0);
        wait(cx, |_| first.stopped());
        visual.run_until_parked();
        assert!(visual.debug_bounds("toolbar-stop").is_none());

        let at = center_of(&mut visual, "toolbar-run");
        assert_eq!(titlebar_requests(&mut visual, &requests, at, true), 0);
        let second = f.wait_for_job("build", 1, cx);
        visual.run_until_parked();
        let at = center_of(&mut visual, "toolbar-stop");
        assert_eq!(titlebar_requests(&mut visual, &requests, at, true), 0);
        wait(cx, |_| second.stopped());
        cx.quit();
    }

    #[gpui::test]
    fn debug_and_configurations_keep_their_click_without_the_titlebar_action(
        cx: &mut TestAppContext,
    ) {
        let fixture = crate::debug_tests::node_fixture(cx, true);
        let requests = count_titlebar_requests(cx);
        let owner = fixture.view(cx);
        let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
        visual.simulate_resize(gpui::size(length(1200.), length(620.)));
        visual.run_until_parked();
        assert_available(
            &mut visual,
            &[
                ActionId::RunConfigurations,
                ActionId::RunSelected,
                ActionId::DebugSelected,
            ],
        );
        assert_empty_titlebar_regions(&mut visual, &requests, WIDE_PROJECT_TITLEBAR);

        let at = center_of(&mut visual, "toolbar-configurations");
        assert_eq!(titlebar_requests(&mut visual, &requests, at, false), 0);
        owner.read_with(&visual, |view, _| {
            assert!(view.run_menu_target && view.menu.is_some())
        });
        dismiss_popups(&mut visual, &owner);
        let at = center_of(&mut visual, "toolbar-configurations");
        assert_eq!(titlebar_requests(&mut visual, &requests, at, true), 0);
        dismiss_popups(&mut visual, &owner);

        let at = center_of(&mut visual, "toolbar-debug");
        assert_eq!(titlebar_requests(&mut visual, &requests, at, true), 0);
        owner.read_with(&visual, |view, _| {
            assert!(
                view.debug_commands()
                    .iter()
                    .any(|command| matches!(command, crate::state::debug::DebugCommand::Launch(_))),
                "{:?}",
                view.debug_commands()
            );
        });
    }

    #[gpui::test]
    fn the_narrow_overflow_button_keeps_its_click_without_the_titlebar_action(
        cx: &mut TestAppContext,
    ) {
        init(cx);
        let requests = count_titlebar_requests(cx);
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.project_root = Some(std::path::PathBuf::from("a-long-project-name".repeat(8)));
            view
        });
        let owner = window.root(cx).unwrap();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.simulate_resize(gpui::size(length(320.), length(620.)));
        visual.run_until_parked();
        assert!(visual.debug_bounds("toolbar-title").is_none());
        assert_empty_titlebar_regions(
            &mut visual,
            &requests,
            ["toolbar-project", "toolbar-run", "toolbar-overflow"],
        );
        let at = center_of(&mut visual, "toolbar-overflow");
        assert_eq!(titlebar_requests(&mut visual, &requests, at, false), 0);
        owner.read_with(&visual, |view, _| assert!(view.menu.is_some()));
        dismiss_popups(&mut visual, &owner);
        let at = center_of(&mut visual, "toolbar-overflow");
        assert_eq!(titlebar_requests(&mut visual, &requests, at, true), 0);
    }

    #[gpui::test]
    fn the_welcome_header_turns_only_empty_space_into_the_titlebar_action(cx: &mut TestAppContext) {
        init(cx);
        let requests = count_titlebar_requests(cx);
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.welcome = Some(crate::welcome::Welcome::new());
            view
        });
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        assert_empty_titlebar_regions(
            &mut visual,
            &requests,
            ["toolbar-title", "toolbar-settings"],
        );
        let at = center_of(&mut visual, "toolbar-settings");
        assert_eq!(titlebar_requests(&mut visual, &requests, at, true), 0);
    }
}
