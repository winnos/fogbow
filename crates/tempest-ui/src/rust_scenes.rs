use crate::{
    foundation::Foundation,
    state::{
        diagnostics::{Diagnostic, Severity},
        dock::ToolWindowId,
        problems_window::Filter,
        rust_scenes::RustScene,
        rust_settings::{CheckCommand, Draft},
        settings_dialog::Page,
        test_runs::LastRun,
    },
    web_completion::scene_answer,
};
use gpui::{Context, Window};
use std::ffi::OsString;
use tempest_lsp::{
    lifecycle::{Encoding, ServerId, State},
    web::{ServerKind, install_hint},
};
use tempest_test::{RunnerKind, Scope, Status, TestEvent, TestReport};
use tempest_text::{EditCommand, EditKind};

pub(crate) const RUST_SCENE_SERVER: ServerId = ServerId(3);
const METHODS: [&str; 2] = ["render", "repeat"];
const GUTTER_TESTS: [(&str, Status); 2] = [
    ("greets_the_given_name", Status::Passed),
    ("greets_rust_by_default", Status::Failed),
];
const TESTS_WINDOW_FAILURE: &str = "greets_rust_by_default";

impl Foundation {
    pub fn prepare_rust_scene_driver(&mut self, run_path: OsString) {
        self.prepare_web_scene_driver();
        // Run and test actions otherwise resolve PATH from a login shell.
        self.run_environment = Some(run_path);
    }

    pub fn prepare_rust_server_live_scene(&mut self, run_path: OsString) {
        self.run_environment = Some(run_path);
    }

    pub fn arrange_rust_scene(
        &mut self,
        scene: RustScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.web_document_path(scene.file()) else {
            return;
        };
        if !self
            .documents
            .active()
            .is_some_and(|doc| doc.matches_file_path(&path))
        {
            self.open_document(path, cx);
            self.focus_editor(window, cx);
        }
        self.hold_scene_caret(cx);
        if !self.web_document_ready(scene.file()) {
            return;
        }
        match scene {
            RustScene::StatusNotInstalled => {
                if self.web_lsp.scene_status.is_none() {
                    let hint = install_hint(ServerKind::Rust).expect("Rust install hint");
                    self.web_lsp.scene_status =
                        Some((ServerKind::Rust, State::NotFound(hint.into())));
                    cx.notify();
                    return;
                }
                if !self.web_language_server_menu_visible() {
                    self.toggle_web_language_server_menu(cx);
                    if let Some(menu) = &mut self.menu {
                        menu.animate = false;
                    }
                }
            }
            RustScene::Completion if self.web_lsp.scene_status.is_none() => {
                self.arrange_rust_completion(window, cx);
            }
            RustScene::Diagnostics if self.web_lsp.scene_status.is_none() => {
                self.arrange_rust_diagnostics(window, cx);
            }
            RustScene::Settings if self.settings_dialog.is_none() => {
                self.arrange_rust_settings(window, cx);
            }
            RustScene::ServerLive
                if self.server_trust() == Some(true)
                    && self.tests.state.last.is_none()
                    && self.scene_holds_cargo_test() =>
            {
                self.run_tests(tempest_test::Scope::All, cx)
                    .expect("start scene Cargo tests");
            }
            RustScene::RunGutter => {
                if self.tests.state.last.is_none() {
                    self.arrange_rust_test_gutter(cx);
                }
                if self.menu.is_none()
                    && self.cargo_gutter_scene_ready()
                    && let Some(row) = self
                        .documents
                        .active()
                        .and_then(|doc| self.cargo_main_row(doc))
                    && let Some(anchor) = self.run_gutter_menu_anchor(row, window, cx)
                    && self.show_cargo_gutter_menu(row, anchor, cx)
                    && let Some(menu) = &mut self.menu
                {
                    menu.animate = false;
                }
            }
            RustScene::TestsWindow
                if self.tests.state.last.is_none()
                    && self.documents.active().is_some_and(|doc| {
                        self.test_discovery_ready(doc) && self.test_runner(doc).is_some()
                    }) =>
            {
                self.arrange_rust_tests_window(window, cx);
            }
            _ => {}
        }
    }

    pub fn rust_scene_ready(&self, scene: RustScene) -> bool {
        self.web_document_ready(scene.file())
            && self.scene_caret_held()
            && self.completion_requests_settled()
            && self.hover_request.is_none()
            && match scene {
                RustScene::Highlight => true,
                RustScene::ServerLive => {
                    self.web_lsp_settled()
                        && (!self.scene_holds_cargo_test() || self.tests.state.last.is_some())
                }
                RustScene::StatusNotInstalled => self.web_language_server_menu_visible(),
                RustScene::Completion => METHODS
                    .iter()
                    .all(|label| self.json_completion_ready(label, false)),
                RustScene::Diagnostics => {
                    let counts = self.problems_window.model.counts;
                    self.problems_window_showing()
                        && counts.get(Filter::Errors) == 1
                        && counts.get(Filter::Warnings) == 1
                        && self
                            .diagnostic_targets
                            .iter()
                            .filter(|target| target.diagnostic.server == RUST_SCENE_SERVER)
                            .count()
                            == 2
                }
                RustScene::Settings => {
                    self.settings_dialog
                        .as_ref()
                        .is_some_and(|dialog| dialog.page == Page::Rust)
                        && self.settings_sidebar_revealed()
                        && self.lsp_shutdown_started
                }
                RustScene::RunGutter => {
                    self.cargo_run.gutter_menu.is_some()
                        && self.cargo_gutter_scene_ready()
                        && self.lsp_shutdown_started
                        && !self.tests.state.running
                        && self.documents.active().is_some_and(|doc| {
                            self.test_discovery_ready(doc)
                                && doc.key().is_some_and(|key| {
                                    let tests = self.tests.state.gutter_tests(key.path());
                                    GUTTER_TESTS.iter().all(|(name, status)| {
                                        tests.iter().any(|test| {
                                            test.chain == ["tests", *name] && test.status == *status
                                        })
                                    })
                                })
                        })
                }
                RustScene::TestsWindow => {
                    let state = &self.tests.state;
                    self.lsp_shutdown_started
                        && !state.running
                        && self.dock.showing(ToolWindowId::Tests)
                        && state
                            .visible_rows()
                            .selected()
                            .is_some_and(|key| !state.output_for(key).console.is_empty())
                }
            }
    }

    fn scene_holds_cargo_test(&self) -> bool {
        self.project_root
            .as_ref()
            .is_some_and(|root| root.join("hold-cargo-test-for-shutdown").is_file())
    }

    fn arrange_rust_test_gutter(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.documents.active() else {
            return;
        };
        let Some(runner) = self.test_runner(doc) else {
            return;
        };
        let file = doc.key().expect("listed Rust test file").path().to_owned();
        let epoch = self.tests.state.begin(crate::state::test_runs::LastRun {
            package_dir: runner.package_dir.clone(),
            scope: Scope::File(file.clone()),
            options: Default::default(),
            coverage: false,
        });
        self.tests.last_runner = Some(RunnerKind::Cargo);
        for (name, status) in GUTTER_TESTS {
            self.update_test_run(
                epoch,
                Ok(TestEvent::Finished {
                    file: file.clone(),
                    test: TestReport {
                        names: vec!["tests".into(), name.into()],
                        status,
                        line: None,
                        failures: Vec::new(),
                        duration_ms: None,
                        projects: Vec::new(),
                    },
                }),
                cx,
            );
        }
        self.update_test_run(
            epoch,
            Ok(TestEvent::Completed {
                report: None,
                code: Some(101),
                signal: None,
            }),
            cx,
        );
    }

    fn arrange_rust_tests_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.canonical_file_operation_root.clone() else {
            return;
        };
        let main = root.join("src/main.rs");
        let lib = root.join("src/lib.rs");
        let epoch = self.tests.state.begin(LastRun {
            package_dir: root,
            scope: Scope::All,
            options: Default::default(),
            coverage: false,
        });
        self.tests.last_runner = Some(RunnerKind::Cargo);
        for (file, label) in [
            (&main, "rust-sample · bin rust-sample"),
            (&lib, "rust-sample · lib rust_sample"),
        ] {
            self.update_test_run(
                epoch,
                Ok(TestEvent::CargoTarget {
                    file: file.clone(),
                    source: file.clone(),
                    label: Some(label.into()),
                }),
                cx,
            );
        }
        for (file, names, status, line) in [
            (
                &main,
                &["tests", "greets_the_given_name"][..],
                Status::Passed,
                Some(16),
            ),
            (
                &main,
                &["tests", TESTS_WINDOW_FAILURE],
                Status::Failed,
                Some(21),
            ),
            (
                &main,
                &["tests", "greets_from_the_environment"],
                Status::Skipped,
                None,
            ),
            (&lib, &["Greeting (line 7)"], Status::Passed, Some(7)),
        ] {
            self.update_test_run(
                epoch,
                Ok(TestEvent::Finished {
                    file: file.clone(),
                    test: TestReport {
                        names: names.iter().map(|name| (*name).into()).collect(),
                        status,
                        line,
                        duration_ms: None,
                        failures: Vec::new(),
                        projects: Vec::new(),
                    },
                }),
                cx,
            );
        }
        self.update_test_run(
            epoch,
            Ok(TestEvent::TestOutput {
                file: main,
                names: vec!["tests".into(), TESTS_WINDOW_FAILURE.into()],
                stderr: false,
                text: "thread 'tests::greets_rust_by_default' panicked at src/main.rs:22:9:\nassertion `left == right` failed\n  left: \"Hello, world!\"\n right: \"Hello, Rust!\"\n".into(),
            }),
            cx,
        );
        self.update_test_run(
            epoch,
            Ok(TestEvent::Completed {
                report: None,
                code: Some(101),
                signal: None,
            }),
            cx,
        );
        let state = &mut self.tests.state;
        state.flush_rows();
        let failed = state.rows.rows().iter().find(|row| {
            state.rows.get(&row.key).is_some_and(|result| {
                result.status == Status::Failed && result.name == TESTS_WINDOW_FAILURE
            })
        });
        state.rows.select(failed.map(|row| row.key.clone()));
        if !self.dock.showing(ToolWindowId::Tests) {
            self.toggle_tool_window(ToolWindowId::Tests, window, cx);
        }
    }

    fn arrange_rust_completion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let doc = self.documents.active().unwrap();
        let source = doc.buffer.as_ref().unwrap().to_string();
        let Some(receiver) = source.find("self.render()") else {
            return;
        };
        let start = receiver + "self.".len();
        self.focus_editor(window, cx);
        self.select_at(start, false, false, cx);
        self.select_at(start + "render()".len(), true, false, cx);
        self.edit(EditCommand::Insert("re"), EditKind::Isolated, cx);
        let version = self.documents.active().unwrap().version;
        self.seed_web_completion(scene_answer(version, &METHODS, 2), start, cx);
        self.set_rust_scene_ready_status(cx);
        self.hold_scene_caret(cx);
    }

    fn arrange_rust_diagnostics(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let doc = self.documents.active().unwrap();
        let source = doc.buffer.as_ref().unwrap().to_string();
        let original = "let name = name.trim();";
        let Some(start) = source.find(original) else {
            return;
        };
        let replacement = "let unused = name.trim();\n        let name: &str = 42;";
        self.focus_editor(window, cx);
        self.select_at(start, false, false, cx);
        self.select_at(start + original.len(), true, false, cx);
        self.edit(EditCommand::Insert(replacement), EditKind::Isolated, cx);
        let unused = start + "let ".len();
        let mismatch = start + replacement.len() - "42;".len();
        self.select_at(mismatch, false, false, cx);
        let doc = self
            .documents
            .get_mut(self.documents.active.unwrap())
            .unwrap();
        doc.diagnostics.receive_local(
            RUST_SCENE_SERVER,
            vec![
                Diagnostic::local(
                    RUST_SCENE_SERVER,
                    unused..unused + "unused".len(),
                    Severity::Warning,
                    "rust-analyzer",
                    Some("unused_variables".into()),
                    "unused variable: `unused`".into(),
                ),
                Diagnostic::local(
                    RUST_SCENE_SERVER,
                    mismatch..mismatch + "42".len(),
                    Severity::Error,
                    "rust-analyzer",
                    Some("E0308".into()),
                    "mismatched types: expected `&str`, found integer".into(),
                ),
            ],
            doc.version,
            doc.version,
        );
        self.set_rust_scene_ready_status(cx);
        if !self.problems_window_showing() {
            self.toggle_tool_window(ToolWindowId::Problems, window, cx);
        }
        self.sync_problems_window();
        self.hold_scene_caret(cx);
    }

    fn set_rust_scene_ready_status(&mut self, cx: &mut Context<Self>) {
        self.web_lsp.scene_status = Some((
            ServerKind::Rust,
            State::Ready {
                encoding: Encoding::Utf8,
                generation: 1,
            },
        ));
        cx.notify();
    }

    fn arrange_rust_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hint = install_hint(ServerKind::Rust).expect("Rust install hint");
        self.web_lsp.scene_status = Some((ServerKind::Rust, State::NotFound(hint.into())));
        self.open_settings_dialog(Page::Rust, window, cx);
        if let Some(dialog) = &mut self.settings_dialog {
            let mut example = self.settings.clone();
            example.rust_analyzer_path = "tools/rust-analyzer".into();
            example.rust_analyzer_arguments = "--log-file 'analyzer.log'".into();
            example.rust_check_command = CheckCommand::Clippy;
            example.rust_cargo_features = "cli, serde".into();
            dialog.rust = Some(Draft::new(&example));
        }
        self.hold_scene_caret(cx);
    }
}
