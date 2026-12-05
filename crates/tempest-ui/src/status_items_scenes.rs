use gpui::{App, Context, Window};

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
};

const FILE: &str = "styles/app.scss";
const PORT: u16 = 47831;

impl StatusItemsScene {
    fn file(self) -> &'static str {
        match self {
            Self::Narrow => "README.md",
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
        if kind == StatusItemsScene::Live {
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
        if kind == StatusItemsScene::Narrow && self.settings_error.is_none() {
            // Exercise overflow with a real settings notice and fixed file status.
            if let Some(path) = self.web_document_path("narrow/ui.json")
                && let Ok(source) = std::fs::read_to_string(path)
                && let Err(error) = tempest_project::jsonc::parse("ui.json", &source)
            {
                self.apply_settings(Err(error), cx);
            }
        }
        self.hold_scene_caret(cx);
    }

    pub fn status_items_scene_ready(&self, kind: StatusItemsScene, cx: &Context<Self>) -> bool {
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
        match kind {
            StatusItemsScene::Live => {
                keep_awake::held(cx) == Held::On
                    && shells == 1
                    && runs == 1
                    && matches!(ports.as_slice(), [row]
                        if row.port == PORT
                            && matches!(row.source, Source::Run(_))
                            && row.url == "http://127.0.0.1:47831/")
                    && tasks == 1
                    && self.file_watchers.running_jobs().count() == 1
            }
            StatusItemsScene::Idle => {
                keep_awake::held(cx) == Held::Off
                    && shells == 0
                    && runs == 0
                    && ports.is_empty()
                    && tasks == 0
            }
            StatusItemsScene::Narrow => {
                self.settings_error.is_some()
                    && tasks == 0
                    && self
                        .tooltips
                        .bounds_for(OVERFLOW)
                        .is_some_and(|bounds| bounds.width > 0.)
            }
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
    use gpui::{TestAppContext, size};

    use super::*;
    use crate::{refactor_test_support::Workbench, theme_adapter::length, tree::TreeScene};

    #[gpui::test]
    fn idle_and_narrow_scenes_reach_ready(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("status-items-sample");
        let sample = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/status-items-sample");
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
        for (kind, width) in [
            (StatusItemsScene::Idle, 1440.),
            (StatusItemsScene::Narrow, 640.),
        ] {
            work.visual
                .simulate_resize(size(length(width), length(900.)));
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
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
                if ready && (kind != StatusItemsScene::Narrow || work.bounds(OVERFLOW).is_some()) {
                    break;
                }
                if std::time::Instant::now() >= deadline {
                    let bounds = [
                        "statusbar",
                        "language-server-status",
                        "web-server-status",
                        "file-watchers-status",
                        "caret-position",
                        "status-items",
                        "status-item-keep-awake",
                        "status-item-terminals",
                        "status-item-ports",
                        "status-item-background-tasks",
                        OVERFLOW,
                    ]
                    .map(|selector| (selector, work.bounds(selector)));
                    panic!("{kind:?} never became ready: {bounds:?}");
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        assert!(work.bounds(OVERFLOW).is_some());
        assert!(work.bounds("caret-position").is_some());
        assert!(work.bounds("status-line-ending").is_some());
    }
}
