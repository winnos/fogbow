//! The toolbar shares the existing titlebar row and the common menu/tooltip hosts.
use crate::{
    actions,
    foundation::{Foundation, navigation_button},
    state::{
        actions::ActionId,
        label::single_line,
        theme::TypeStyle,
        toolbar::{ADD_CONFIGURATION, CONTROLS, Title, title_budget},
        tooltip::{Content, Rect},
    },
    theme_adapter::{ThemeAdapter, color, length, weight},
};
use gpui::{prelude::*, *};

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
        let left_fixed =
            left_origin + s.metric.toolbar_button_width * 2. + s.space.step_0_5 + s.space.step_2;
        let config_label = self.run_selector_label();
        let config_width = (measure_style(&config_label, &s.typography.ui_md_medium).ceil()
            + s.metric.menu_chevron_size
            + s.space.step_1_5
            + s.space.step_2 * 2.)
            .clamp(
                s.metric.toolbar_selector_min_width,
                s.metric.toolbar_selector_max_width,
            );
        let right_width = config_width
            + s.space.step_1
            + s.metric.toolbar_button_width * 3.
            + s.space.step_0_5
            + s.space.step_2
            + s.space.step_3;
        let width: f32 = window.viewport_size().width.into();
        let project_width =
            natural_project_width.min((width - left_fixed - right_width - s.space.step_6).max(0.));
        let vcs_width = self.vcs_widget_width(
            &measure,
            s,
            width - left_fixed - project_width - right_width - s.space.step_6,
        );
        let left_end = left_fixed + project_width + vcs_width;
        let budget = title_budget(width, left_end, right_width, s.space.step_6);
        let title = Title::for_path(
            self.project_root
                .as_deref()
                .unwrap_or(std::path::Path::new("")),
            self.documents.active().map(|doc| doc.path.as_path()),
        )
        .fit(budget, measure);
        let title_width = measure(&title.directory, false) + measure(&title.name, true);
        let project_bounds = self.project_widget_bounds.clone();
        let project = div()
            .id("toolbar-project")
            .debug_selector(|| "toolbar-project".into())
            .relative()
            .w(length(project_width))
            .h(length(s.metric.toolbar_widget_height))
            .flex_shrink_0()
            .px(length(s.space.step_2))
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
            .gap(length(s.space.step_0_5))
            .child(self.tooltips.anchor(
                "back",
                Content::Action(ActionId::Back),
                navigation_button(
                    ActionId::Back,
                    ActionId::Back.spec().enabled(&self.action_context(), true),
                    a,
                ),
                a,
            ))
            .child(
                self.tooltips.anchor(
                    "forward",
                    Content::Action(ActionId::Forward),
                    navigation_button(
                        ActionId::Forward,
                        ActionId::Forward
                            .spec()
                            .enabled(&self.action_context(), true),
                        a,
                    ),
                    a,
                ),
            );
        if self.project_root.is_some() {
            left = left
                .child(div().w(length(s.space.step_1)).flex_shrink_0())
                .child(project)
                .children((vcs_width > 0.).then(|| {
                    div()
                        .w(length(vcs_width - s.space.step_0_5))
                        .flex_shrink_0()
                        .child(self.vcs_widget(a, window))
                }));
        }
        let mut right = div()
            .absolute()
            .right(length(s.space.step_3))
            .top(length(s.space.step_1))
            .h(length(s.metric.toolbar_widget_height))
            .flex()
            .items_center();
        let context = self.action_context();
        for (index, action) in [
            ActionId::RunConfigurations,
            ActionId::RunSelected,
            ActionId::DebugSelected,
            ActionId::Settings,
        ]
        .into_iter()
        .enumerate()
        {
            let control = CONTROLS
                .iter()
                .find(|control| control.action == action)
                .expect("registered toolbar control");
            let gap = match index {
                1 => s.space.step_1,
                2 => s.space.step_0_5,
                3 => s.space.step_2,
                _ => s.space.step_0,
            };
            right = right.child(div().w(length(gap)).flex_shrink_0());
            let handler = action != ActionId::RunConfigurations || self.can_edit_configurations();
            let enabled = action.spec().enabled(&context, handler);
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
                .when(enabled, |el| {
                    el.hover(|style| style.bg(color(a.theme.color.fill_hover)))
                        .active(|style| style.bg(color(a.theme.color.fill_active)))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, window, cx| {
                            window.dispatch_action(actions::action(action), cx)
                        })
                });
            button = if let Some(icon) = control.icon {
                button.w(length(s.metric.toolbar_button_width)).child(
                    svg()
                        .path(icon)
                        .size(length(s.metric.icon_sm))
                        .text_color(color(tint)),
                )
            } else {
                let bounds = self.run_widget_bounds.clone();
                button
                    .relative()
                    .w(length(config_width))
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
            let tooltip = reason.map_or(Content::ToolbarAction(action), |message| {
                Content::Text(message.into())
            });
            right = right.child(self.tooltips.anchor(control.target, tooltip, button, a));
        }
        div()
            .id("titlebar")
            .debug_selector(|| "titlebar".into())
            .relative()
            .flex_shrink_0()
            .h(length(s.metric.titlebar_height))
            .border_b(length(s.border.hairline))
            .border_color(color(a.theme.color.border_subtle))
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
        theme_adapter::ThemeAdapter,
    };
    use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};
    fn init(cx: &mut TestAppContext) {
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            app.bind_keys(actions::key_bindings(app));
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
        visual.simulate_keystrokes("down down enter");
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
        for control in CONTROLS {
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
}
