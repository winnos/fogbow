use std::{fs, io, path::Path, sync::Arc};

use gpui::{Context, Window};
use tempest_lsp::lifecycle::ServerId;

use crate::{
    foundation::Foundation,
    state::{
        diagnostics::{Diagnostic, Severity},
        dock::ToolWindowId,
        problems_window::{Filter, Tab},
        project_problems::Status,
        quality_scenes::{QualityScene, SaveActionsScene},
        save_actions::{Outcome, State, Step, StepReport, StopReason},
    },
};

const FILES: [(&str, &str); 3] = [
    (
        "src/cart.ts",
        "const quantity: number = '2';\nconst coupon = 'SAVE10';\n",
    ),
    ("src/shipping.ts", "const carrier = selectCarrier();\n"),
    ("src/tax.ts", "export const rate = 0.08;\n"),
];

pub fn prepare_problems_fixture(root: &Path) -> io::Result<()> {
    fs::create_dir_all(root.join("src/session"))?;
    fs::write(root.join("src/session/store.ts"), "export {};\n")?;
    for (path, source) in FILES {
        fs::write(root.join(path), source)?;
    }
    Ok(())
}

impl Foundation {
    pub fn arrange_quality_scene(
        &mut self,
        kind: QualityScene,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if kind == QualityScene::Notice {
            self.code_quality.notice = Some((
                "ESLint fixes were not applied: the file changed".into(),
                None,
            ));
            cx.notify();
            return;
        }
        if kind == QualityScene::WorkerLive {
            if self.documents.tabs.is_empty() {
                self.open_document(root.join("flat.js"), cx);
            }
            return;
        }
        if kind == QualityScene::PrettierNotice {
            let reason = tempest_format::Unavailable::ToolMissing(tempest_format::Tool::Prettier);
            self.code_quality.notice = Some((reason.to_string(), None));
            cx.notify();
            return;
        }
        if let QualityScene::SaveActions(kind) = kind {
            self.arrange_save_actions_scene(kind, root, window, cx);
            return;
        }
        if self.project_root.as_deref() != Some(root) {
            // Inject a snapshot without discovering a TypeScript server.
            self.folder_trust = None;
            self.open_project(root.to_owned(), cx);
            if kind != QualityScene::EslintHover {
                self.arrange_tree(crate::tree::TreeScene::Main, cx);
            }
            window.set_window_title(&crate::project_switch::window_title(root));
            for (path, _) in FILES.into_iter().rev() {
                if !matches!(
                    kind,
                    QualityScene::ProjectErrors
                        | QualityScene::Untrusted
                        | QualityScene::EslintHover
                ) || path == FILES[0].0
                {
                    self.open_document(root.join(path), cx);
                }
            }
            return;
        }
        if !self.documents_ready() || !self.active_syntax_ready() || self.problems_window_showing()
        {
            return;
        }
        if kind == QualityScene::EslintHover {
            if !self
                .active_diagnostic_codes()
                .iter()
                .any(|code| code == "no-unused-vars")
            {
                self.inject_scene_eslint();
                cx.notify();
            } else if let Some(target) = self
                .diagnostic_targets
                .iter()
                .find(|target| target.diagnostic.server == crate::eslint::ESLINT_SERVER)
                .cloned()
            {
                self.diagnostic_hover.point(Some(target), false, 0);
                self.diagnostic_hover.tick(0, 0, 0);
                cx.notify();
            }
            return;
        }
        if !matches!(kind, QualityScene::Empty | QualityScene::Untrusted) {
            for doc in &mut self.documents.tabs {
                let diagnostics = match doc.path.strip_prefix(root).ok().and_then(Path::to_str) {
                    Some("src/cart.ts") => vec![
                        entry(
                            25..28,
                            Severity::Error,
                            "2322",
                            "Type 'string' is not assignable to type 'number'.",
                        ),
                        entry(
                            35..41,
                            Severity::Warning,
                            "6133",
                            "'coupon' is declared but its value is never read.",
                        ),
                    ],
                    Some("src/shipping.ts") => vec![entry(
                        16..29,
                        Severity::Error,
                        "2304",
                        "Cannot find name 'selectCarrier'.",
                    )],
                    Some("src/tax.ts") => vec![entry(
                        13..17,
                        Severity::Hint,
                        "80001",
                        "An explicit type can clarify this export.",
                    )],
                    _ => continue,
                };
                doc.diagnostics.entries = Arc::new(diagnostics);
                doc.diagnostics.revision += 1;
            }
        }
        if kind == QualityScene::EslintProblems {
            self.inject_scene_eslint();
        }
        self.sync_project_errors(cx);
        self.code_quality.project.problems.status = if kind == QualityScene::Untrusted {
            Status::Untrusted
        } else {
            Status::Done
        };
        if kind == QualityScene::ProjectErrors {
            let file = |path: &str, code: &str, message: &str| tempest_format::TscDiagnostic {
                location: Some(tempest_format::TscLocation {
                    path: root.join(path),
                    line: 1,
                    column: 17,
                }),
                code: code.into(),
                message: message.into(),
            };
            let project = &mut self.code_quality.project.problems;
            project.replace(vec![
                tempest_format::TscDiagnostic {
                    location: None,
                    code: "TS2688".into(),
                    message: "Cannot find type definition file for 'shipping'.".into(),
                },
                file(FILES[1].0, "TS2304", "Cannot find name 'selectCarrier'."),
                file(
                    FILES[2].0,
                    "TS6133",
                    "'rate' is declared but its value is never read.",
                ),
            ]);
        }
        let model = &mut self.problems_window.model;
        model.tab = match kind {
            QualityScene::File | QualityScene::Empty => Tab::File,
            QualityScene::Project
            | QualityScene::Filtered
            | QualityScene::ProjectErrors
            | QualityScene::Untrusted
            | QualityScene::EslintProblems => Tab::Project,
            QualityScene::EslintHover | QualityScene::Notice | QualityScene::WorkerLive => return,
            QualityScene::PrettierNotice => return,
            QualityScene::SaveActions(_) => return,
        };
        if kind == QualityScene::Filtered {
            model.filters.toggle(Filter::Warnings);
        }
        self.toggle_tool_window(ToolWindowId::Problems, window, cx);
        self.sync_problems_window();
        self.problems_window.model.tree_mut().move_selection(1);
    }

    pub fn quality_scene_ready(&self, kind: QualityScene) -> bool {
        match kind {
            QualityScene::EslintHover => {
                return self.diagnostic_hover.visible().is_some_and(|target| {
                    target.diagnostic.server == crate::eslint::ESLINT_SERVER
                        && target.diagnostic.header_detail() == "eslint · no-unused-vars"
                });
            }
            QualityScene::Notice => return self.code_quality.notice.is_some(),
            QualityScene::WorkerLive => {
                return self.eslint_worker_pid().is_some()
                    && self
                        .active_diagnostic_codes()
                        .iter()
                        .any(|code| code == "no-unused-vars");
            }
            QualityScene::PrettierNotice => return self.code_quality.notice.is_some(),
            QualityScene::SaveActions(kind) => return self.save_actions_scene_ready(kind),
            _ => {}
        }
        let model = &self.problems_window.model;
        self.problems_window_showing()
            && match kind {
                QualityScene::File => model.tab == Tab::File && model.tree().len() == 2,
                QualityScene::Project => model.tab == Tab::Project && model.tree().len() == 7,
                QualityScene::Filtered => {
                    model.tab == Tab::Project
                        && !model.filters.includes(Filter::Warnings)
                        && model.tree().len() == 6
                }
                QualityScene::Empty => model.tab == Tab::File && model.tree().is_empty(),
                QualityScene::ProjectErrors => {
                    model.tab == Tab::Project
                        && model.tree().len() == 9
                        && self.code_quality.project.problems.status == Status::Done
                }
                QualityScene::Untrusted => {
                    model.tab == Tab::Project
                        && model.tree().is_empty()
                        && self.code_quality.project.problems.status == Status::Untrusted
                }
                QualityScene::EslintProblems => {
                    model.tab == Tab::Project && model.tree().len() == 8
                }
                QualityScene::EslintHover | QualityScene::Notice | QualityScene::WorkerLive => {
                    false
                }
                QualityScene::PrettierNotice => false,
                QualityScene::SaveActions(_) => false,
            }
    }

    fn inject_scene_eslint(&mut self) {
        use tempest_format::{EslintDiagnostic, EslintPosition, EslintReport};
        let Some((doc, key, buffer)) = self
            .documents
            .active()
            .and_then(|doc| Some((doc, doc.key()?.clone(), doc.server_snapshot()?)))
        else {
            return;
        };
        self.publish_eslint(
            doc.id,
            doc.version,
            key,
            buffer,
            Some(EslintReport {
                ignored: false,
                diagnostics: vec![EslintDiagnostic {
                    start: EslintPosition { line: 1, column: 6 },
                    end: EslintPosition {
                        line: 1,
                        column: 12,
                    },
                    severity: tempest_format::Severity::Warning,
                    message: "'coupon' is assigned a value but never used.".into(),
                    rule: Some("no-unused-vars".into()),
                    fatal: false,
                }],
            }),
        );
    }
}

fn entry(
    range: std::ops::Range<usize>,
    severity: Severity,
    code: &str,
    message: &str,
) -> Diagnostic {
    Diagnostic {
        server: ServerId(0),
        range,
        severity,
        unnecessary: false,
        deprecated: false,
        source: Some("typescript".into()),
        code: Some(code.into()),
        message: message.into(),
    }
}

const SAVE_ACTIONS_FILE: &str = "src/checkout.ts";

pub fn prepare_save_actions_fixture(root: &Path) -> io::Result<()> {
    fs::create_dir(root.join("src"))?;
    fs::write(
        root.join(SAVE_ACTIONS_FILE),
        "export function subtotal(unitPrice: number, quantity: number) {\n  return unitPrice * quantity;\n}\n",
    )
}

impl Foundation {
    fn arrange_save_actions_scene(
        &mut self,
        kind: SaveActionsScene,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = root.join(SAVE_ACTIONS_FILE);
        if self.project_root.as_deref() != Some(root) {
            self.folder_trust = None;
            self.open_project(root.to_owned(), cx);
            window.set_window_title(&crate::project_switch::window_title(root));
            self.open_document(path, cx);
            return;
        }
        let Some(id) = self
            .documents
            .active()
            .filter(|doc| doc.matches_file_path(&path))
            .filter(|_| self.documents_ready() && self.active_syntax_ready())
            .map(|doc| doc.id)
        else {
            return;
        };
        use std::time::Duration;
        let report = |step, outcome, ms| StepReport {
            step,
            outcome,
            duration: Duration::from_millis(ms),
        };
        let reports = match kind {
            SaveActionsScene::Running => {
                self.inject_running_save_actions_scene(id, cx);
                return;
            }
            SaveActionsScene::Failed | SaveActionsScene::Report => vec![
                report(Step::OptimizeImports, Outcome::Applied, 38),
                report(
                    Step::EslintFix,
                    Outcome::Failed("Invalid ESLint configuration".into()),
                    64,
                ),
                report(Step::Reformat, Outcome::Applied, 26),
                report(Step::Cleanup, Outcome::Unchanged, 1),
            ],
            SaveActionsScene::Stopped => vec![
                report(Step::OptimizeImports, Outcome::Applied, 34),
                report(
                    Step::Reformat,
                    Outcome::Stopped(StopReason::FileChanged),
                    91,
                ),
            ],
        };
        self.save_actions.insert(id, State::Done { reports });
        if kind == SaveActionsScene::Report {
            self.open_save_actions_report(cx);
        }
        cx.notify();
    }

    fn save_actions_scene_ready(&self, kind: SaveActionsScene) -> bool {
        let state = self
            .documents
            .active
            .and_then(|id| self.save_actions.get(&id));
        match (kind, state) {
            (SaveActionsScene::Running, Some(State::Running { .. })) => true,
            (SaveActionsScene::Failed, Some(State::Done { reports })) => reports
                .iter()
                .any(|report| matches!(report.outcome, Outcome::Failed(_))),
            (SaveActionsScene::Stopped, Some(State::Done { reports })) => reports
                .iter()
                .any(|report| report.outcome == Outcome::Stopped(StopReason::FileChanged)),
            (SaveActionsScene::Report, Some(State::Done { .. })) => self
                .dialog
                .as_ref()
                .is_some_and(|dialog| dialog.title == crate::save_actions_status::REPORT_TITLE),
            _ => false,
        }
    }
}
