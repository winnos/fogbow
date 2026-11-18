use crate::tooltip::TooltipHost;
use crate::tree::{OpenFileRequest, ProjectTree, TreeScene};
use crate::{
    actions, specimen,
    state::{
        actions::{ActionContext, ActionId},
        focus::{FocusRegion, FocusState},
        stripe::{BUTTONS, Button, Group, ProjectPanel},
        tooltip::Content,
    },
    theme_adapter::{ThemeAdapter, color, length, shadow, weight},
};
use gpui::{prelude::*, *};
use std::path::PathBuf;
use std::time::Duration;

pub struct Foundation {
    focus: FocusState,
    focus_handle: FocusHandle,
    specimen: bool,
    font_sample_recorded: bool,
    about_open: bool,
    tooltips: TooltipHost,
    project: Option<Entity<ProjectTree>>,
    requested_file: Option<PathBuf>,
    panel: ProjectPanel,
}

impl Foundation {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let mut shell = Self {
            focus: FocusState::default(),
            focus_handle,
            specimen: false,
            font_sample_recorded: false,
            about_open: false,
            project: None,
            requested_file: None,
            panel: ProjectPanel::new(cx.global::<ThemeAdapter>().scales.metric.tree_width_default),
            tooltips: TooltipHost::new(cx.global::<ThemeAdapter>().scales.motion.tooltip_delay_ms),
        };
        shell.show_shell(cx);
        shell
    }

    pub fn show_shell(&mut self, cx: &mut Context<Self>) {
        self.specimen = false;
        cx.notify();
    }

    pub fn show_specimen(&mut self, cx: &mut Context<Self>) {
        self.specimen = true;
        cx.notify();
    }

    fn focus_region(&mut self, region: FocusRegion, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.set(region);
        if let Some(project) = &self.project {
            project.update(cx, |tree, cx| {
                tree.set_focused(region == FocusRegion::Tree, cx)
            });
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub fn open_project(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        let project = cx.new(|cx| ProjectTree::new(root, cx));
        cx.subscribe(&project, |this, _, request: &OpenFileRequest, cx| {
            this.requested_file = Some(request.0.clone());
            cx.notify();
        })
        .detach();
        self.project = Some(project);
        cx.notify();
    }

    pub fn arrange_tree(&mut self, scene: TreeScene, cx: &mut Context<Self>) {
        if let Some(project) = &self.project {
            project.update(cx, |tree, cx| tree.arrange(scene, cx));
        }
    }

    pub fn root_loaded(&self, cx: &App) -> bool {
        self.project
            .as_ref()
            .is_some_and(|tree| tree.read(cx).state.root_loaded())
    }
    pub fn expand_tree_path(&mut self, path: &str, cx: &mut Context<Self>) -> bool {
        self.project
            .as_ref()
            .is_some_and(|tree| tree.update(cx, |tree, cx| tree.expand_path(path, cx)))
    }
    pub fn scroll_tree(&mut self, offset: f32, cx: &mut Context<Self>) {
        if let Some(tree) = &self.project {
            tree.update(cx, |tree, cx| tree.scroll_to_offset(offset, cx));
        }
    }
    pub fn tree_scene_ready(&self, cx: &App) -> bool {
        self.project
            .as_ref()
            .is_some_and(|tree| tree.read(cx).scene_ready())
    }

    pub fn focus_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_region(FocusRegion::Editor, window, cx);
    }

    pub fn tooltip_visible(&self) -> bool {
        self.tooltips.visible()
    }

    fn hover_tooltip(&mut self, id: Option<&str>, cx: &mut Context<Self>) {
        if self.tooltips.hover(id) {
            let delay = self.tooltips.delay_ms();
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(delay))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.tooltips.tick();
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    pub fn hover_tooltip_when_laid_out(&mut self, id: &'static str, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(10))
                    .await;
                match this.update(cx, |this, cx| {
                    if this.tooltips.has_target(id) {
                        this.hover_tooltip(Some(id), cx);
                        true
                    } else {
                        false
                    }
                }) {
                    Ok(true) | Err(_) => break,
                    Ok(false) => (),
                }
            }
        })
        .detach();
    }

    pub fn request_about(&mut self, cx: &mut Context<Self>) {
        self.tooltips.hide_on_input();
        self.about_open = true;
        cx.notify();
    }

    pub fn dismiss_about(&mut self, cx: &mut Context<Self>) {
        self.about_open = false;
        cx.notify();
    }

    pub fn toggle_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.panel.toggle(&mut self.focus);
        if let Some(project) = &self.project {
            project.update(cx, |tree, cx| {
                tree.set_focused(self.focus.owns(FocusRegion::Tree), cx)
            });
        }
        window.focus(&self.focus_handle, cx);
        self.tooltips.hide_on_input();
        cx.notify();
    }

    fn stripe_button(&mut self, button: &Button, a: &ThemeAdapter) -> AnyElement {
        let live = button.action == ActionId::Project;
        let open = live && self.panel.visible;
        let mut element = div()
            .id(button.target)
            .debug_selector({
                let target = button.target;
                move || target.to_string()
            })
            .size(length(a.scales.metric.stripe_button_size))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(length(a.scales.radius.sm))
            .when(open, |el| el.bg(color(a.theme.color.fill_active)))
            .child(
                svg()
                    .path(button.icon)
                    .size(length(a.scales.metric.icon_md))
                    .text_color(color(if open {
                        a.theme.color.text_primary
                    } else if live {
                        a.theme.color.text_secondary
                    } else {
                        a.theme.color.text_disabled
                    })),
            );
        if live {
            element = element
                .cursor_pointer()
                .when(!open, |el| {
                    el.hover(|style| style.bg(color(a.theme.color.fill_hover)))
                })
                .active(|style| style.bg(color(a.theme.color.fill_active)))
                .on_click(|_, window, cx| window.dispatch_action(Box::new(actions::Project), cx));
        }
        self.tooltips
            .anchor(button.target, Content::Action(button.action), element, a)
            .into_any_element()
    }

    fn stripe(&mut self, a: &ThemeAdapter) -> Stateful<Div> {
        let group = |this: &mut Self, group| {
            div()
                .flex()
                .flex_col()
                .gap(length(a.scales.space.step_1))
                .children(
                    BUTTONS
                        .iter()
                        .filter(|b| b.group == group)
                        .map(|b| this.stripe_button(b, a))
                        .collect::<Vec<_>>(),
                )
        };
        div()
            .id("stripe")
            .flex_shrink_0()
            .w(length(a.scales.metric.stripe_width))
            .border_r(length(a.scales.border.hairline))
            .border_color(color(a.theme.color.border_subtle))
            .py(length(a.scales.space.step_1_5))
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .child(group(self, Group::Top))
            .child(group(self, Group::Bottom))
    }

    fn action_context(&self) -> ActionContext {
        ActionContext {
            dialog_open: self.about_open,
            ..Default::default()
        }
    }

    fn about_dialog(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Div {
        div()
            .absolute()
            .top(length(a.scales.space.step_0))
            .left(length(a.scales.space.step_0))
            .size_full()
            .bg(color(a.theme.color.surface_scrim))
            .flex()
            .justify_center()
            .child(
                div()
                    .absolute()
                    .top(relative(a.scales.metric.dialog_top_fraction))
                    .w(length(a.scales.metric.dialog_width))
                    .p(length(a.scales.space.step_5))
                    .pb(length(a.scales.space.step_4))
                    .bg(color(a.theme.color.surface_overlay))
                    .rounded(length(a.scales.radius.lg))
                    .shadow(shadow(a.theme.shadow.dialog))
                    .border(length(a.theme.shadow.dialog.ring.width))
                    .border_color(color(a.theme.shadow.dialog.ring.color))
                    .flex()
                    .flex_col()
                    .gap(length(a.scales.space.step_4))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(length(a.scales.space.step_2))
                            .child(
                                svg()
                                    .path("icons/info.svg")
                                    .size(length(a.scales.metric.icon_lg))
                                    .text_color(color(a.theme.color.accent_fg)),
                            )
                            .child(
                                div()
                                    .text_size(length(a.scales.typography.ui_lg.size))
                                    .line_height(length(a.scales.typography.ui_lg.line))
                                    .child(ActionId::About.spec().title),
                            ),
                    )
                    .child(
                        div()
                            .text_color(color(a.theme.color.text_secondary))
                            .child(format!("Tempest {}", env!("CARGO_PKG_VERSION"))),
                    )
                    .child(
                        div().flex().justify_end().child(
                            div()
                                .id("about-ok")
                                .h(length(a.scales.metric.button_height))
                                .min_w(length(a.scales.metric.button_min_width))
                                .px(length(a.scales.space.step_3))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(length(a.scales.radius.md))
                                .bg(color(a.theme.color.accent_base))
                                .text_color(color(a.theme.color.text_on_accent))
                                .font_weight(weight(&a.scales.typography.ui_md_strong))
                                .border(length(a.scales.border.focus))
                                .border_color(color(a.theme.color.focus_ring))
                                .on_click(cx.listener(|this, _, _, cx| this.dismiss_about(cx)))
                                .child("OK"),
                        ),
                    ),
            )
    }
}

pub fn navigation_button(id: ActionId, adapter: &ThemeAdapter) -> Stateful<Div> {
    let icon = match id {
        ActionId::Back => "icons/arrow-left.svg",
        ActionId::Forward => "icons/arrow-right.svg",
        _ => unreachable!("only navigation actions have navigation buttons"),
    };
    div()
        .id(id.spec().title)
        .w(length(adapter.scales.metric.toolbar_button_width))
        .h(length(adapter.scales.metric.toolbar_button_height))
        .flex()
        .items_center()
        .justify_center()
        .rounded(length(adapter.scales.radius.sm))
        .text_color(color(adapter.theme.color.text_disabled))
        .child(
            svg()
                .path(icon)
                .size(length(adapter.scales.metric.icon_sm))
                .text_color(color(adapter.theme.color.text_disabled)),
        )
}

impl Render for Foundation {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let a = cx.global::<ThemeAdapter>();
        if self.specimen {
            if !self.font_sample_recorded {
                specimen::record_font_runs(a, window, cx);
                self.font_sample_recorded = true;
            }
            return specimen::render(a).into_any_element();
        }
        let context = self.action_context();
        self.tooltips.begin_frame();
        div()
            .id("app-shell")
            .relative()
            .track_focus(&self.focus_handle)
            .when(ActionId::Quit.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|_, _: &actions::Quit, _, cx| cx.quit()))
            })
            .when(ActionId::Project.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::Project, window, cx| {
                    this.toggle_project(window, cx)
                }))
            })
            .when(ActionId::About.spec().enabled(&context, true), |el| {
                el.on_action(cx.listener(|this, _: &actions::About, _, cx| this.request_about(cx)))
            })
            .on_hover(cx.listener(|this, hovered, _, cx| {
                if !hovered {
                    this.hover_tooltip(None, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, _, _, cx| {
                    this.tooltips.hide_on_input();
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.about_open {
                    return;
                }
                if event.pressed_button.is_some() {
                    this.tooltips.hide_on_input();
                    cx.notify();
                    return;
                }
                let id = this
                    .tooltips
                    .target_at(event.position.x.into(), event.position.y.into());
                this.hover_tooltip(id.as_deref(), cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.tooltips.hide_on_input();
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    this.tooltips.hide_on_input();
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                this.tooltips.hide_on_input();
                cx.notify();
                if this.about_open {
                    if matches!(event.keystroke.key.as_str(), "escape" | "enter") {
                        this.dismiss_about(cx);
                    }
                    cx.stop_propagation();
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(color(a.theme.color.surface_chrome))
            .text_color(color(a.theme.color.text_primary))
            .font_family(a.ui_family())
            .text_size(length(a.scales.typography.ui_md.size))
            .line_height(length(a.scales.typography.ui_md.line))
            .when(crate::measurement::enabled(), |el| {
                el.child(crate::measurement::input_observer())
            })
            .child(
                div()
                    .id("titlebar")
                    .flex()
                    .flex_shrink_0()
                    .h(length(a.scales.metric.titlebar_height))
                    .border_b(length(a.scales.border.hairline))
                    .border_color(color(a.theme.color.border_subtle))
                    // Preserve the native traffic-light cluster; align navigation to its system centre.
                    .pl(length(
                        a.scales.space.step_8 * 2.
                            + a.scales.space.step_2
                            + a.scales.border.hairline,
                    ))
                    .pt(length(a.scales.space.step_1))
                    .gap(length(a.scales.space.step_0_5))
                    .child(self.tooltips.anchor(
                        "back",
                        Content::Action(ActionId::Back),
                        navigation_button(ActionId::Back, a),
                        a,
                    ))
                    .child(self.tooltips.anchor(
                        "forward",
                        Content::Action(ActionId::Forward),
                        navigation_button(ActionId::Forward, a),
                        a,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(length(a.scales.space.step_0))
                    .child(self.stripe(a))
                    .when(self.panel.visible, |el| {
                        el.child(
                            div()
                                .id("project-region")
                                .debug_selector(|| "project-region".into())
                                .flex_shrink_0()
                                .w(length(self.panel.width))
                                .min_w(length(a.scales.metric.tree_width_min))
                                .border_r(length(a.scales.border.hairline))
                                .border_color(color(a.theme.color.border_subtle))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        this.focus_region(FocusRegion::Tree, window, cx)
                                    }),
                                )
                                .children(self.project.clone()),
                        )
                    })
                    .child(
                        div()
                            .id("editor-column")
                            .debug_selector(|| "editor-column".into())
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(length(a.scales.space.step_0))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.focus_region(FocusRegion::Editor, window, cx)
                                }),
                            )
                            .child(
                                div()
                                    .id("tabstrip")
                                    .flex_shrink_0()
                                    .h(length(a.scales.metric.tabstrip_height))
                                    .border_b(length(a.scales.border.hairline))
                                    .border_color(color(a.theme.color.border_subtle)),
                            )
                            .child(
                                div()
                                    .id("editor-region")
                                    .flex_1()
                                    .bg(color(a.theme.color.surface_editor)),
                            ),
                    ),
            )
            .child(
                div()
                    .id("statusbar")
                    .flex_shrink_0()
                    .h(length(a.scales.metric.statusbar_height))
                    .border_t(length(a.scales.border.hairline))
                    .border_color(color(a.theme.color.border_subtle)),
            )
            .when_some(self.tooltips.render(a), |el, tooltip| el.child(tooltip))
            .when(self.about_open, |el| el.child(self.about_dialog(a, cx)))
            .into_any_element()
    }
}

#[cfg(test)]
mod stripe_tests {
    use super::Foundation;
    use crate::state::theme::Appearance;
    use crate::{
        actions,
        state::{actions::ActionId, focus::FocusRegion, stripe::BUTTONS},
        theme_adapter::ThemeAdapter,
    };
    use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};

    #[gpui::test]
    fn project_shortcut_hides_and_restores_the_retained_tree(cx: &mut TestAppContext) {
        let fixture = tempfile::Builder::new()
            .prefix("Dự án thử ")
            .tempdir()
            .unwrap();
        std::fs::create_dir(fixture.path().join("src")).unwrap();
        std::fs::write(fixture.path().join("src/a.ts"), "export const a = 1;\n").unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            app.bind_keys(actions::key_bindings(app));
        });
        let window = cx.add_window(|window, cx| {
            let mut shell = Foundation::new(window, cx);
            shell.open_project(fixture.path().to_owned(), cx);
            shell
        });
        let shell = window.root(cx).unwrap();
        cx.run_until_parked();
        shell.update(cx, |shell, cx| {
            assert!(!shell.expand_tree_path("src", cx));
        });
        cx.run_until_parked();
        let tree = shell.read_with(cx, |shell, _| shell.project.clone().unwrap());
        tree.read_with(cx, |tree, _| assert!(tree.state.is_expanded(&[0])));
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        let before = visual.debug_bounds("project-region").unwrap();
        visual.simulate_keystrokes("cmd-1");
        visual.run_until_parked();
        shell.read_with(&visual, |shell, _| {
            assert!(!shell.panel.visible);
            assert!(shell.focus.owns(FocusRegion::Editor));
            assert_eq!(shell.project.as_ref(), Some(&tree));
        });
        assert!(visual.debug_bounds("project-region").is_none());
        let editor = visual.debug_bounds("editor-column").unwrap();
        let adapter = ThemeAdapter::new(Appearance::Dark);
        assert_eq!(f32::from(editor.left()), adapter.scales.metric.stripe_width);
        visual.simulate_keystrokes("cmd-1");
        visual.run_until_parked();
        assert_eq!(visual.debug_bounds("project-region").unwrap(), before);
        tree.read_with(&visual, |tree, _| {
            assert!(tree.state.is_expanded(&[0]));
            assert!(tree.state.is_loaded(&[0]));
            assert_eq!(tree.state.len(), 2);
        });
        let button = visual.debug_bounds("stripe-project").unwrap();
        visual.simulate_mouse_down(button.center(), MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_up(button.center(), MouseButton::Left, Modifiers::default());
        visual.run_until_parked();
        assert!(!shell.read_with(&visual, |shell, _| shell.panel.visible));
    }

    #[gpui::test]
    fn future_stripe_button_ignores_click_and_key(cx: &mut TestAppContext) {
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            app.bind_keys(actions::key_bindings(app));
        });
        let window = cx.add_window(|window, cx| Foundation::new(window, cx));
        let shell = window.root(cx).unwrap();
        cx.run_until_parked();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        let terminal = visual.debug_bounds("stripe-terminal").unwrap();
        visual.simulate_mouse_down(terminal.center(), MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_up(terminal.center(), MouseButton::Left, Modifiers::default());
        visual.simulate_keystrokes("alt-f12");
        visual.run_until_parked();
        assert!(shell.read_with(&visual, |shell, _| shell.panel.visible));
        visual.update(|window, app| {
            for button in BUTTONS.iter().filter(|b| b.action != ActionId::Project) {
                assert!(!window.is_action_available(actions::action(button.action).as_ref(), app));
            }
        });
    }
}
