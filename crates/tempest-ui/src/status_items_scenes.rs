use gpui::{App, Context, MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, Window, point};

use crate::{
    foundation::Foundation,
    keep_awake,
    state::{
        dock::{Side, ToolWindowId},
        git::Repo,
        keep_awake::{Held, Mode},
        lsp::Mark,
        ports::Source,
        runs::Identity,
        scenes::StatusItemsScene,
    },
    status_items::{OVERFLOW, PORTS},
    status_popover::Kind,
    theme_adapter::length,
};

const FILE: &str = "styles/app.scss";
const PORT: u16 = 47831;

impl StatusItemsScene {
    fn live(self) -> bool {
        matches!(
            self,
            Self::Live | Self::TerminalsMenu | Self::PortsPopover | Self::TasksPopover
        )
    }

    fn narrow(self) -> bool {
        matches!(self, Self::Narrow | Self::OverflowMenu)
    }

    fn overlay(self) -> Option<(&'static str, MouseButton)> {
        let selector = match self {
            Self::KeepAwakeMenu => "status-item-keep-awake",
            Self::TerminalsMenu => "status-item-terminals",
            Self::PortsPopover | Self::PortsEmpty => "status-item-ports",
            Self::TasksPopover => "status-item-background-tasks",
            Self::ContextMenu => return Some(("status-item-keep-awake", MouseButton::Right)),
            Self::OverflowMenu => OVERFLOW,
            Self::Live | Self::Idle | Self::Narrow => return None,
        };
        Some((selector, MouseButton::Left))
    }
}

impl StatusItemsScene {
    fn file(self) -> &'static str {
        match self {
            Self::Narrow | Self::OverflowMenu => "README.md",
            _ => FILE,
        }
    }
}

impl Foundation {
    pub fn arrange_status_items_scene(
        &mut self,
        kind: StatusItemsScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.server_trust() != Some(true) || self.dialog.is_some() {
            return;
        }
        // The fixture's Sass file is for the watcher. It needs no lint worker.
        self.settings.stylelint_enabled = false;
        let Some(path) = self.web_document_path(kind.file()) else {
            return;
        };
        if !self
            .documents
            .active()
            .is_some_and(|doc| doc.matches_file_path(&path))
        {
            self.open_document(path, cx);
            self.focus_editor(window, cx);
            self.hold_scene_caret(cx);
            return;
        }
        if !self.status_items_scene_file_ready(kind) {
            return;
        }
        let power_save = kind == StatusItemsScene::PortsEmpty;
        self.set_power_save(power_save, cx);
        if kind == StatusItemsScene::ContextMenu && self.settings.status_bar_items_ports {
            self.settings.status_bar_items_ports = false;
            cx.notify();
            return;
        }
        if kind.live() {
            if self.settings.keep_awake_mode != Mode::On {
                self.settings.keep_awake_mode = Mode::On;
                self.sync_keep_awake(Some(Mode::On), cx);
                cx.notify();
            }
            if self.terminal.is_none() {
                self.terminal_environment.shell = "/bin/sh".into();
                self.terminal_environment.args = vec!["-i".into()];
                self.terminal_environment
                    .env
                    .push(("ENV".into(), "/dev/null".into()));
            }
            self.ensure_shell_session(window, cx);
            if !self
                .runs
                .model
                .entries()
                .iter()
                .any(|run| run.label == "dev")
                && let Some(dev) = self
                    .run_configs
                    .saved
                    .iter()
                    .find(|entry| entry.name == "dev")
                    .cloned()
            {
                self.start_run(
                    Identity::Saved(dev.name.clone()),
                    &dev.name,
                    dev.target,
                    window,
                    cx,
                );
                if self.dock.showing(ToolWindowId::Run) {
                    self.hide_dock_side(self.dock.side_of(ToolWindowId::Run), window, cx);
                }
            }
            if !self.file_watchers.state.rules.is_empty()
                && !self.file_watchers.live_save_sent
                && let Some(id) = self.documents.active
            {
                self.file_watchers.live_save_sent = true;
                self.save_document(id, cx);
            }
        }
        if kind.narrow() && self.settings_error.is_none() {
            // Exercise overflow with a real settings notice and fixed file status.
            if let Some(path) = self.web_document_path("narrow/ui.json")
                && let Ok(source) = std::fs::read_to_string(path)
                && let Err(error) = tempest_project::jsonc::parse("ui.json", &source)
            {
                self.apply_settings(Err(error), cx);
            }
        }
        self.hold_scene_caret(cx);
        if self.menu.is_none()
            && self.status_items.popover.is_none()
            && self.status_items_scene_bar_ready(kind, cx)
            && let Some((selector, button)) = kind.overlay()
            && let Some(bounds) = self.tooltips.bounds_for(selector)
        {
            let position = point(
                length(bounds.x + bounds.width / 2.),
                length(bounds.y + bounds.height / 2.),
            );
            let view = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                window.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        button,
                        position,
                        click_count: 1,
                        ..Default::default()
                    }),
                    cx,
                );
                window.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        button,
                        position,
                        click_count: 1,
                        ..Default::default()
                    }),
                    cx,
                );
                let _ = view.update(cx, |view, _| {
                    if let Some(menu) = &mut view.menu {
                        menu.animate = false;
                    }
                });
            });
        }
    }

    pub fn status_items_scene_ready(&self, kind: StatusItemsScene, cx: &Context<Self>) -> bool {
        if !self.status_items_scene_bar_ready(kind, cx) {
            return false;
        }
        use StatusItemsScene::*;
        let popover = self.status_items.popover.as_ref().map(|panel| panel.kind());
        let menu = self
            .menu
            .as_ref()
            .filter(|menu| !menu.animate && self.status_item_menu_visible());
        let rows_match = |expected: &[(&str, bool)]| {
            menu.is_some_and(|menu| {
                menu.state.levels[0]
                    .rows
                    .iter()
                    .map(|row| (row.title(), row.checked))
                    .eq(expected.iter().copied())
            })
        };
        match kind {
            Live | Idle | Narrow => true,
            KeepAwakeMenu => rows_match(&[("Off", true), ("While Running", false), ("On", false)]),
            TerminalsMenu => {
                rows_match(&[("Terminal — 1 live", false), ("Run — 1 running", false)])
            }
            PortsPopover | PortsEmpty => popover == Some(Kind::Ports),
            TasksPopover => popover == Some(Kind::BackgroundTasks),
            ContextMenu => rows_match(&[
                ("Keep Awake", true),
                ("Terminals", true),
                ("Ports", false),
                ("Background Tasks", true),
                ("Agent Chat", true),
            ]),
            OverflowMenu => {
                let hidden = [
                    ("status-item-keep-awake", "Keep Awake"),
                    ("status-item-terminals", "Terminals — 0"),
                    (PORTS, "Ports — 0"),
                    ("status-item-background-tasks", "Background Tasks — 0"),
                ]
                .into_iter()
                .filter_map(|(id, title)| (!self.tooltips.has_target(id)).then_some((title, false)))
                .collect::<Vec<_>>();
                !hidden.is_empty() && rows_match(&hidden)
            }
        }
    }

    fn status_items_scene_bar_ready(&self, kind: StatusItemsScene, cx: &Context<Self>) -> bool {
        if !self.status_items_scene_file_ready(kind)
            || self.dialog.is_some()
            || self.server_trust() != Some(true)
            || self.lsp_status.presentation(self.server_trust()).0 == Mark::Busy
            || matches!(self.git.state.repo, Repo::Opening)
            || !self.scene_caret_held()
            || self.status_items.ports.scan_in_flight()
            || self.dock.visible_on(Side::Bottom)
        {
            return false;
        }
        let tasks = self.background_tasks(cx).count();
        let (shells, runs) = self.status_scene_terminal_counts(cx);
        let ports = &self.status_items.ports.rows;
        if kind.live() {
            keep_awake::held(cx) == Held::On
                && shells == 1
                && runs == 1
                && matches!(ports.as_slice(), [row]
                        if row.port == PORT
                            && matches!(row.source, Source::Run(_))
                            && row.url == "http://127.0.0.1:47831/")
                && tasks == 1
                && self.file_watchers.running_jobs().count() == 1
        } else if kind.narrow() {
            self.settings_error.is_some()
                && tasks == 0
                && self.tooltips.bounds_for(OVERFLOW).is_some()
        } else {
            self.power_save() == (kind == StatusItemsScene::PortsEmpty)
                && (kind != StatusItemsScene::ContextMenu || !self.settings.status_bar_items_ports)
                && keep_awake::held(cx) == Held::Off
                && shells == 0
                && runs == 0
                && ports.is_empty()
                && tasks == 0
        }
    }

    fn status_scene_terminal_counts(&self, cx: &App) -> (usize, usize) {
        let shells = self
            .terminal
            .as_ref()
            .map_or(0, |panel| panel.read(cx).live().count());
        (shells, self.active_status_runs().count())
    }

    fn status_items_scene_file_ready(&self, kind: StatusItemsScene) -> bool {
        self.documents.active().is_some_and(|doc| {
            doc.buffer.is_some()
                && self
                    .web_document_path(kind.file())
                    .is_some_and(|path| doc.matches_file_path(&path))
                && self.active_syntax_ready()
        })
    }

    pub fn status_items_scene_evidence(
        &self,
        kind: StatusItemsScene,
        cx: &Context<Self>,
    ) -> String {
        let anchors = [
            "language-server-status",
            "status-item-keep-awake",
            "status-item-terminals",
            PORTS,
            "status-item-background-tasks",
            OVERFLOW,
        ]
        .map(|id| (id, self.tooltips.bounds_for(id)));
        format!(
            "trust={:?} file={} caret={} tasks={} scan={} dock={} notice={} anchors={anchors:?}",
            self.server_trust(),
            self.status_items_scene_file_ready(kind),
            self.scene_caret_held(),
            self.background_tasks(cx).count(),
            self.status_items.ports.scan_in_flight(),
            self.dock.visible_on(Side::Bottom),
            self.settings_error.is_some(),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::{
        path::Path,
        time::{Duration, Instant},
    };

    use gpui::{TestAppContext, size};

    use super::*;
    use crate::{refactor_test_support::Workbench, tree::TreeScene};

    fn fixture(cx: &mut TestAppContext) -> (Workbench, tempfile::TempDir) {
        cx.executor().allow_parking();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("status-items-sample");
        let sample =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/status-items-sample");
        crate::npm_hints_tests::copy_tree(&sample, &root);
        let mut work = Workbench::new(&root, cx);
        work.update(|view, _, cx| {
            view.begin_folder_trust(temp.path().join("trust"), cx);
            view.arrange_tree(TreeScene::Main, cx);
        });
        work.until("trust prompt", |work| {
            work.read(|view, _| view.trust_dialog_visible())
        });
        work.update(|view, _, cx| view.answer_folder_trust(true, cx));
        (work, temp)
    }

    fn finish(work: &mut Workbench, kind: StatusItemsScene, width: f32, expected: &'static str) {
        work.update(|view, _, cx| {
            view.clear_menu(cx);
            view.close_status_popover(cx);
        });
        work.visual
            .simulate_resize(size(length(width), length(900.)));
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            work.settle();
            let ready = work.update(|view, window, cx| {
                if !view.tree_scene_ready(cx) {
                    return false;
                }
                if !view.status_items_scene_ready(kind, cx) {
                    view.arrange_status_items_scene(kind, window, cx);
                }
                view.status_items_scene_ready(kind, cx)
            });
            work.settle();
            if ready && work.bounds(expected).is_some() {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{kind:?} never became ready with {expected}"
            );
            work.visual
                .executor()
                .advance_clock(Duration::from_millis(25));
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[gpui::test]
    fn idle_and_menu_scenes_reach_ready(cx: &mut TestAppContext) {
        use StatusItemsScene::*;
        let (mut work, _temp) = fixture(cx);

        finish(&mut work, Idle, 1440., "status-item-keep-awake");
        for name in [
            "status-item-terminals-count",
            "status-item-ports-count",
            "status-item-background-tasks-count",
        ] {
            assert!(work.bounds(name).is_none());
        }
        finish(&mut work, Narrow, 640., OVERFLOW);
        assert!(work.bounds("caret-position").is_some());
        assert!(work.bounds("status-line-ending").is_some());
        finish(&mut work, OverflowMenu, 640., "menu-row-0-0");
        finish(&mut work, KeepAwakeMenu, 1440., "menu-row-0-2");
        finish(
            &mut work,
            PortsEmpty,
            1440.,
            "No listening ports from processes Tempest started",
        );
        assert!(work.bounds("power-save-indicator").is_some());
        finish(&mut work, ContextMenu, 1440., "menu-row-0-3");
        assert!(work.bounds("menu-row-0-4").is_some());
        assert!(work.bounds("status-item-ports").is_none());
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn the_live_bar_and_popovers_reach_ready_with_real_children(cx: &mut TestAppContext) {
        use StatusItemsScene::*;
        let (mut work, _temp) = fixture(cx);

        finish(&mut work, Live, 1440., "status-item-ports-count");
        assert!(work.bounds("status-item-terminals-count").is_some());
        assert!(work.bounds("status-item-background-tasks-count").is_some());
        finish(&mut work, TerminalsMenu, 1440., "menu-row-0-1");
        finish(&mut work, PortsPopover, 1440., "ports-row-0");
        assert!(work.bounds("ports-open-0").is_some());
        finish(&mut work, TasksPopover, 1440., "background-task-row-0");
    }
}
