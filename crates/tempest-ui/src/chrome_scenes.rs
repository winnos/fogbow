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
        scenes::ChromeScene,
    },
    theme_adapter::{capture_size, length},
};

pub fn scene_capture_size(name: &str) -> Size<Pixels> {
    match name {
        "header-narrow" | "header-overflow-menu" => size(length(640.), length(900.)),
        _ => capture_size(),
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
}
