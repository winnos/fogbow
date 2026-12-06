use std::{path::Path, sync::Arc};

use gpui::{Context, EntityInputHandler, Window};
use tempest_test::{
    Failure, Location, RunnerKind, Scope, Status, TestEvent, TestReport, list_tests_for,
};

use crate::{
    foundation::Foundation,
    state::{
        actions::ActionId,
        diagnostics::{Diagnostic, Severity},
        dock::ToolWindowId,
        git_markers::{ChangeKind, Marker},
        scenes::TestScene,
        test_runs::LastRun,
    },
};

pub const GUTTER_FILE: &str = "checkout.test.js";
pub const GUTTER_SOURCE: &str = "describe('checkout', () => {
  test('applies a discount', () => {});
});

test('totals the order', () => {});
test('refunds the payment', () => {});
test.skip('validates a voucher', () => {});
test('saves the receipt', () => {});
";

pub const RESULTS_FILE: &str = "pricing.test.js";
pub const RESULTS_SOURCE: &str = "describe('pricing', () => {
  test('totals the order', () => {});
  test('rounds fractional tax', () => {});
  test.skip('accepts a voucher', () => {});
  test('saves the receipt', () => {});
  test('formats tiếng Việt', () => {});
});
";

pub const SUBJECT_FILE: &str = "pricing.js";
pub const SUBJECT_SOURCE: &str =
    "export function total(price, tax) {\n  return Math.round(price * (1 + tax) * 100) / 100;\n}\n";
pub const SUBJECT_SPEC_FILE: &str = "pricing.spec.js";
pub const SUBJECT_SPEC_SOURCE: &str = "test('keeps zero prices at zero', () => {});\n";

pub const DEBUG_TEST_FILE: &str = "tax.test.js";
pub const DEBUG_TEST_SOURCE: &str = "test('rounds fractional tax', () => {
  const total = Math.round(12.455 * 100) / 100;
  expect(total).toBe(12.46);
});
";

pub fn prepare_test_debug_menu_fixture(root: &Path) -> std::io::Result<()> {
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };

    fs::write(
        root.join("package.json"),
        r#"{"devDependencies":{"jest":"30"}}"#,
    )?;
    let package = root.join("node_modules/jest");
    let shims = root.join("node_modules/.bin");
    fs::create_dir_all(&package)?;
    fs::create_dir_all(&shims)?;
    fs::write(package.join("package.json"), r#"{"bin":{"jest":"cli.js"}}"#)?;
    let entry = package.join("cli.js");
    fs::write(&entry, "#!/usr/bin/env node\n")?;
    fs::set_permissions(&entry, fs::Permissions::from_mode(0o755))?;
    symlink("../jest/cli.js", shims.join("jest"))
}

impl Foundation {
    pub fn arrange_test_scene(
        &mut self,
        kind: TestScene,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let requires_trust = matches!(
            kind,
            TestScene::WindowFailedOutput | TestScene::GutterMenuDebug
        );
        if self.project_root.as_deref() != Some(root) {
            self.open_project(root.to_owned(), cx);
            window.set_window_title(&crate::project_switch::window_title(root));
            if requires_trust && let Some(directory) = self.config_directory.clone() {
                self.begin_folder_trust(directory, cx);
            }
        }
        if requires_trust && self.trust_dialog_visible() {
            self.answer_folder_trust(true, cx);
        }
        if kind == TestScene::SubjectChooser {
            let path = root.join(SUBJECT_FILE);
            if !self.documents.active().is_some_and(|doc| doc.path == path) {
                self.open_document(path, cx);
            } else if self.popup.is_none() {
                self.go_to_test_or_subject(window, cx);
            }
            return;
        }
        if !matches!(
            kind,
            TestScene::GutterIcons | TestScene::GutterMenu | TestScene::GutterMenuDebug
        ) {
            self.arrange_tests_window(kind, root, window, cx);
            return;
        }
        let path = root.join(GUTTER_FILE);
        let Some(doc) = self.documents.active().filter(|doc| doc.path == path) else {
            self.open_document(path, cx);
            return;
        };
        if doc.buffer.is_none() || !self.active_syntax_ready() || !self.test_discovery_ready(doc) {
            return;
        }
        if doc.breakpoints.at(0).is_none() {
            let (id, version) = (doc.id, doc.version);
            self.tests.state.expect_listing(&path, version);
            self.tests.state.set_listed(
                &path,
                version,
                list_tests_for(RunnerKind::Vitest, &path, GUTTER_SOURCE),
            );
            self.focus_editor(window, cx);
            self.select_at(0, false, false, cx);
            self.editor_command(ActionId::Fold, window, cx);
            self.git.marker_root = Some(root.to_owned());
            let doc = self.documents.get_mut(id).expect("test scene document");
            doc.breakpoints.toggle(0);
            doc.changes.publish(
                doc.changes.generation,
                vec![Marker {
                    rows: 0..1,
                    kind: ChangeKind::Modified,
                    staged: false,
                }],
            );
            doc.diagnostics.entries = Arc::new(vec![Diagnostic {
                server: tempest_lsp::lifecycle::ServerId(0),
                range: 10..18,
                severity: Severity::Warning,
                unnecessary: false,
                deprecated: false,
                source: None,
                code: None,
                message: "Review the checkout cases.".into(),
            }]);
            doc.diagnostics.revision += 1;
            if kind == TestScene::GutterIcons {
                let state = &mut self.tests.state;
                let epoch = state.begin(LastRun {
                    package_dir: root.to_owned(),
                    scope: Scope::File(path.clone()),
                    options: Default::default(),
                    coverage: false,
                });
                for (name, status) in [
                    ("totals the order", Status::Passed),
                    ("refunds the payment", Status::Failed),
                    ("validates a voucher", Status::Skipped),
                ] {
                    state.apply(
                        epoch,
                        &TestEvent::Finished {
                            file: path.clone(),
                            test: TestReport {
                                projects: Vec::new(),
                                names: vec![name.into()],
                                status,
                                line: None,
                                duration_ms: None,
                                failures: Vec::new(),
                            },
                        },
                    );
                }
                state.apply(
                    epoch,
                    &TestEvent::Started {
                        file: path.clone(),
                        names: vec!["saves the receipt".into()],
                    },
                );
            }
            cx.notify();
        }
        if matches!(kind, TestScene::GutterMenu | TestScene::GutterMenuDebug)
            && self.menu.is_none()
            && (kind != TestScene::GutterMenuDebug
                || self.test_debug_disabled_reason(&path, None).is_none())
            && let Some(anchor) = self.run_gutter_menu_anchor(0, window, cx)
        {
            self.open_test_run_menu(0, anchor, None, cx);
            if let Some(menu) = &mut self.menu {
                menu.state.key("down");
                if kind == TestScene::GutterMenuDebug {
                    menu.state.key("down");
                }
            }
        }
    }

    pub fn test_scene_ready(&self, kind: TestScene) -> bool {
        if kind == TestScene::SubjectChooser {
            return self.popup.as_ref().is_some_and(|popup| {
                popup.state.mode == crate::state::popup::Mode::ListOnly
                    && popup.test_subject_paths.len() >= 2
            });
        }
        if !matches!(
            kind,
            TestScene::GutterIcons | TestScene::GutterMenu | TestScene::GutterMenuDebug
        ) {
            return self.dock.showing(ToolWindowId::Tests)
                && match kind {
                    TestScene::WindowEmpty => self.tests.state.last.is_none(),
                    TestScene::WindowSearchTelex => {
                        self.tests_search_focused()
                            && self
                                .tests_panel
                                .search
                                .composition()
                                .is_some_and(|mark| mark.text == "tiếng")
                            && self.tests.state.visible_rows().len() == 4
                    }
                    TestScene::WindowResults => self.tests.state.rows.len() == 8,
                    TestScene::WindowFailedOutput => {
                        self.tests_can_rerun()
                            && self.tests.state.rows.selected().is_some_and(|key| {
                                !self.tests.state.output_for(key).failures.is_empty()
                            })
                    }
                    _ => unreachable!("called on a results scene"),
                };
        }
        let Some(doc) = self.documents.active() else {
            return false;
        };
        doc.name() == GUTTER_FILE
            && doc.breakpoints.at(0).is_some()
            && self.active_syntax_ready()
            && match kind {
                TestScene::GutterIcons => self.tests.state.running,
                TestScene::GutterMenu => self.tests.menu_target.is_some() && self.menu.is_some(),
                TestScene::GutterMenuDebug => self.menu.as_ref().is_some_and(|menu| {
                    let level = &menu.state.levels[0];
                    self.tests.menu_target.is_some()
                        && level.highlighted == Some(1)
                        && level
                            .rows
                            .get(1)
                            .is_some_and(|row| row.enabled && row.title() == "Debug 'checkout'")
                }),
                _ => unreachable!("called on a gutter scene"),
            }
    }

    fn arrange_tests_window(
        &mut self,
        kind: TestScene,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.dock.showing(ToolWindowId::Tests) {
            self.toggle_tool_window(ToolWindowId::Tests, window, cx);
        }
        if kind == TestScene::WindowEmpty {
            return;
        }
        let file = root.join(RESULTS_FILE);
        let state = &mut self.tests.state;
        if state.last.is_none() {
            self.tests.last_runner = Some(RunnerKind::Vitest);
            state.expect_listing(&file, 0);
            state.set_listed(
                &file,
                0,
                list_tests_for(RunnerKind::Vitest, &file, RESULTS_SOURCE),
            );
            let epoch = state.begin(LastRun {
                package_dir: root.to_owned(),
                scope: Scope::File(file.clone()),
                options: Default::default(),
                coverage: false,
            });
            for (name, status, ms, failures) in [
                ("totals the order", Status::Passed, 12, Vec::new()),
                (
                    "rounds fractional tax",
                    Status::Failed,
                    148,
                    vec![Failure {
                        stack: vec![tempest_test::StackLine {
                            text: format!("at {}:3:3", file.display()),
                            location: Some(Location {
                                file: file.clone(),
                                line: 3,
                                column: Some(3),
                            }),
                        }],
                        message: "Expected 12.45 to equal 12.46".into(),
                        location: Some(Location {
                            file: file.clone(),
                            line: 3,
                            column: Some(3),
                        }),
                    }],
                ),
                ("accepts a voucher", Status::Skipped, 0, Vec::new()),
                ("formats tiếng Việt", Status::Passed, 1010, Vec::new()),
            ] {
                state.apply_from_runner(
                    epoch,
                    &TestEvent::Finished {
                        file: file.clone(),
                        test: TestReport {
                            projects: Vec::new(),
                            names: vec!["pricing".into(), name.into()],
                            status,
                            line: None,
                            duration_ms: Some(ms),
                            failures,
                        },
                    },
                    RunnerKind::Vitest,
                );
            }
            state.apply(
                epoch,
                &TestEvent::TestOutput {
                    file: file.clone(),
                    names: vec!["pricing".into(), "rounds fractional tax".into()],
                    stderr: false,
                    text: "Tax calculation used the retail price.\n".into(),
                },
            );
            state.apply(
                epoch,
                &TestEvent::Started {
                    file: file.clone(),
                    names: vec!["pricing".into(), "saves the receipt".into()],
                },
            );
            if matches!(
                kind,
                TestScene::WindowFailedOutput | TestScene::WindowSearchTelex
            ) {
                state.stop();
            }
            state.flush_rows();
        }
        if kind == TestScene::WindowFailedOutput {
            state.rows.select(Some(vec![
                "results".into(),
                file.to_string_lossy().into_owned(),
                "pricing".into(),
                "rounds fractional tax".into(),
            ]));
        }
        if kind == TestScene::WindowSearchTelex && !self.tests_search_focused() {
            self.focus_tests_search(window, cx);
            self.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
        }
        cx.notify();
    }
}
