use std::{path::Path, sync::Arc};

use gpui::{Context, Window};
use tempest_test::{RunnerKind, Scope, Status, TestEvent, TestReport, list_tests_for};

use crate::{
    foundation::Foundation,
    state::{
        actions::ActionId,
        diagnostics::{Diagnostic, Severity},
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

impl Foundation {
    pub fn arrange_test_scene(
        &mut self,
        kind: TestScene,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.project_root.as_deref() != Some(root) {
            self.open_project(root.to_owned(), cx);
            window.set_window_title(&crate::project_switch::window_title(root));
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
                        file: path,
                        names: vec!["saves the receipt".into()],
                    },
                );
            }
            cx.notify();
        }
        if kind == TestScene::GutterMenu
            && let Some(anchor) = self.test_gutter_menu_anchor(window, cx)
        {
            self.open_test_run_menu(0, anchor, None, cx);
            if let Some(menu) = &mut self.menu {
                menu.state.key("down");
            }
        }
    }

    pub fn test_scene_ready(&self, kind: TestScene) -> bool {
        let Some(doc) = self.documents.active() else {
            return false;
        };
        doc.name() == GUTTER_FILE
            && doc.breakpoints.at(0).is_some()
            && self.active_syntax_ready()
            && match kind {
                TestScene::GutterIcons => self.tests.state.running,
                TestScene::GutterMenu => self.tests.menu_target.is_some() && self.menu.is_some(),
            }
    }
}
