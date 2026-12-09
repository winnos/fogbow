use gpui::{
    Context, EntityInputHandler, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, PlatformInput,
    Size, Window, point, size,
};
use std::{io, path::Path};

use crate::{
    foundation::Foundation,
    state::{
        actions::ActionId,
        dock::{Side, ToolWindowId},
        git::Repo,
        npm_scripts::Row,
        recent_projects::MENU_LIMIT,
        runs::State,
        scenes::{ChromeScene, Step},
    },
    theme_adapter::{capture_size, length},
};

pub fn scene_capture_size(name: &str) -> Size<Pixels> {
    match name {
        "header-narrow" | "header-overflow-menu" => size(length(640.), length(900.)),
        "status-items-narrow" | "status-items-overflow-menu" => size(length(472.), length(900.)),
        "settings-debugger-small" => size(length(640.), length(320.)),
        _ => capture_size(),
    }
}

#[test]
fn the_small_settings_scene_is_captured_at_640_by_320() {
    assert_eq!(
        scene_capture_size("settings-debugger-small"),
        size(length(640.), length(320.))
    );
}

#[test]
fn narrow_status_items_scenes_are_captured_at_472_by_900() {
    for name in ["status-items-narrow", "status-items-overflow-menu"] {
        assert_eq!(
            scene_capture_size(name),
            size(length(472.), length(900.)),
            "{name}"
        );
    }
}

pub fn seed_chrome_recents(directory: &Path) -> io::Result<()> {
    let mut store = crate::state::recent_projects::Store::load(directory.into());
    for name in [
        "atlas-dashboard",
        "design-system",
        "tiếng Việt",
        "harbor-api",
        "observatory",
        "reader-app",
        "studio-tools",
        "accounts",
        "checkout",
        "accessibility",
        "catalog",
        "từ điển tiếng Việt",
        "search-service",
        "documentation",
    ]
    .into_iter()
    .rev()
    {
        store.record(&Path::new("/Workspace").join(name))?;
    }
    Ok(())
}

impl Foundation {
    pub fn arrange_chrome_scene(
        &mut self,
        kind: ChromeScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match kind {
            ChromeScene::NpmScriptsManagers => self.arrange_manager_dock(window, cx),
            ChromeScene::RunConfigManager => self.arrange_manager_editor(window, cx),
            ChromeScene::HeaderWidgets
            | ChromeScene::HeaderNarrow
            | ChromeScene::HeaderOverflowMenu
            | ChromeScene::HeaderProjectMenu
            | ChromeScene::HeaderRunning => self.arrange_header_scene(kind, window, cx),
            ChromeScene::Welcome | ChromeScene::WelcomeSearch | ChromeScene::WelcomeEmpty => {
                self.arrange_welcome_scene(kind, window, cx)
            }
            ChromeScene::DocksThreeSides
            | ChromeScene::StripeMoveMenu
            | ChromeScene::DockMaximized => self.arrange_dock_scene(kind, window, cx),
        }
    }

    fn arrange_manager_dock(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let tool = ToolWindowId::NpmScripts;
        if self.dock.side_of(tool) != Side::Right {
            self.move_tool_window(tool, Side::Right, window, cx);
        } else if !self.dock.showing(tool) {
            self.show_tool_window(tool, window, cx);
        }
        self.dock.showing(tool)
            && self
                .npm_scripts
                .model
                .rows
                .iter()
                .filter_map(|row| match row {
                    Row::Package { manager, .. } => Some(*manager),
                    _ => None,
                })
                .eq(["pnpm", "Yarn Berry", "npm"])
    }

    fn arrange_header_scene(
        &mut self,
        kind: ChromeScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(configuration) = self.run_configs.selected() else {
            return false;
        };
        if self.run_config_load.is_some()
            || self.run_config_error.is_some()
            || !matches!(self.git.state.repo, Repo::Ready(_))
        {
            return false;
        }

        match kind {
            ChromeScene::HeaderWidgets => self.vcs.bounds.get().width > 0.,
            ChromeScene::HeaderNarrow | ChromeScene::HeaderOverflowMenu => {
                let branch = self.vcs.bounds.get();
                let width: f32 = window.viewport_size().width.into();
                // The toolbar reanchors a collapsed branch to the right-hand chevron.
                if branch.width <= 0. || branch.x < width / 2. {
                    return false;
                }
                if kind == ChromeScene::HeaderNarrow {
                    return true;
                }
                if self.menu.is_none() {
                    let position = point(
                        length(branch.x + branch.width / 2.),
                        length(branch.y + branch.height / 2.),
                    );
                    let view = cx.weak_entity();
                    window.defer(cx, move |window, app| {
                        window.dispatch_event(
                            PlatformInput::MouseDown(MouseDownEvent {
                                position,
                                button: MouseButton::Left,
                                click_count: 1,
                                ..Default::default()
                            }),
                            app,
                        );
                        window.dispatch_event(
                            PlatformInput::MouseUp(MouseUpEvent {
                                position,
                                button: MouseButton::Left,
                                click_count: 1,
                                ..Default::default()
                            }),
                            app,
                        );
                        let _ = view.update(app, |view, _| view.freeze_chrome_scene_menu());
                    });
                }
                self.scene_menu_has_action(ActionId::Branches)
            }
            ChromeScene::HeaderProjectMenu => {
                if self.project_widget_bounds.get().width <= 0. {
                    return false;
                }
                if !self.project_menu_target {
                    self.toggle_project_menu(cx);
                    self.freeze_chrome_scene_menu();
                }
                self.menu.as_ref().is_some_and(|menu| {
                    let rows = &menu.state.levels[0].rows;
                    rows.iter().filter(|row| row.project_path.is_some()).count() == MENU_LIMIT
                        && rows.iter().any(|row| row.annotation == Some("Current"))
                }) && [
                    ActionId::OpenFolder,
                    ActionId::CloneRepository,
                    ActionId::CloseProject,
                ]
                .into_iter()
                .all(|action| self.scene_menu_has_action(action))
            }
            ChromeScene::HeaderRunning => {
                let identity = self.selected_run_identity(configuration);
                if let Some(run) = self
                    .runs
                    .model
                    .entries()
                    .iter()
                    .find(|run| run.identity == identity)
                {
                    return run.state == State::Running && !self.dock.showing(ToolWindowId::Run);
                }
                self.run_selected(window, cx);
                if self.dock.showing(ToolWindowId::Run) {
                    self.hide_dock_side(self.dock.side_of(ToolWindowId::Run), window, cx);
                    self.hold_scene_caret(cx);
                }
                false
            }
            _ => unreachable!("not a header scene"),
        }
    }

    fn freeze_chrome_scene_menu(&mut self) {
        if let Some(menu) = &mut self.menu {
            menu.animate = false;
        }
    }

    fn scene_menu_has_action(&self, action: ActionId) -> bool {
        self.menu.as_ref().is_some_and(|menu| {
            menu.state.levels[0]
                .rows
                .iter()
                .any(|row| row.action == Some(action))
        })
    }

    fn arrange_welcome_scene(
        &mut self,
        kind: ChromeScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.welcome_visible() {
            return false;
        }
        let welcome = self.welcome.as_ref().unwrap();
        if kind == ChromeScene::WelcomeSearch && welcome.state.query.composition().is_none() {
            self.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
        }
        self.hold_scene_caret(cx);
        let welcome = self.welcome.as_ref().unwrap();
        let rows = welcome.rows(cx);
        match kind {
            ChromeScene::Welcome => rows.len() == 14,
            ChromeScene::WelcomeSearch => {
                welcome.state.query.composition().is_some()
                    && welcome.state.query.text() == "tiếng"
                    && rows
                        .iter()
                        .map(|row| row.name.as_str())
                        .eq(["tiếng Việt", "từ điển tiếng Việt"])
            }
            ChromeScene::WelcomeEmpty => {
                crate::project_switch::recent_projects(cx).is_empty() && rows.is_empty()
            }
            _ => unreachable!("not a welcome scene"),
        }
    }

    fn arrange_dock_scene(
        &mut self,
        kind: ChromeScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match kind {
            ChromeScene::DocksThreeSides => {
                if !self.dock.showing(ToolWindowId::Project) {
                    self.show_tool_window(ToolWindowId::Project, window, cx);
                }
                let managers_ready = self.arrange_manager_dock(window, cx);
                let terminal_ready = self.arrange_run_scene(Step::DockTerminal, window, cx);
                managers_ready
                    && terminal_ready
                    && self.root_loaded(cx)
                    && self.dock.active_on(Side::Left) == Some(ToolWindowId::Project)
                    && self.dock.active_on(Side::Right) == Some(ToolWindowId::NpmScripts)
                    && self.dock.active_on(Side::Bottom) == Some(ToolWindowId::Terminal)
            }
            ChromeScene::StripeMoveMenu => {
                if !self.dock.showing(ToolWindowId::Project) {
                    self.show_tool_window(ToolWindowId::Project, window, cx);
                }
                let Some(anchor) = self.tooltips.bounds_for("stripe-project") else {
                    return false;
                };
                if self.menu.is_none() {
                    self.open_stripe_menu(
                        ToolWindowId::Project,
                        point(
                            length(anchor.x + anchor.width / 2.),
                            length(anchor.y + anchor.height / 2.),
                        ),
                        cx,
                    );
                    self.freeze_chrome_scene_menu();
                }
                self.root_loaded(cx)
                    && self.menu.as_ref().is_some_and(|menu| {
                        menu.state.levels[0]
                            .rows
                            .iter()
                            .map(|row| row.title())
                            .eq(["Hide", "Move to"])
                    })
            }
            ChromeScene::DockMaximized => self.arrange_maximized_dock_scene(window, cx),
            _ => unreachable!("not a dock scene"),
        }
    }
}
