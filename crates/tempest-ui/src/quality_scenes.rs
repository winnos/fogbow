use std::{fs, io, path::Path, sync::Arc};

use gpui::{Context, Window};
use tempest_lsp::lifecycle::ServerId;

use crate::{
    foundation::Foundation,
    state::{
        diagnostics::{Diagnostic, Severity},
        dock::ToolWindowId,
        problems_window::{Filter, Tab},
        quality_scenes::QualityScene,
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
    fs::create_dir(root.join("src"))?;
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
        if self.project_root.as_deref() != Some(root) {
            // Inject a snapshot without discovering a TypeScript server.
            self.folder_trust = None;
            self.open_project(root.to_owned(), cx);
            window.set_window_title(&crate::project_switch::window_title(root));
            for (path, _) in FILES.into_iter().rev() {
                self.open_document(root.join(path), cx);
            }
            return;
        }
        if !self.documents_ready() || !self.active_syntax_ready() || self.problems_window_showing()
        {
            return;
        }
        if kind != QualityScene::Empty {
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
        let model = &mut self.problems_window.model;
        model.tab = match kind {
            QualityScene::File | QualityScene::Empty => Tab::File,
            QualityScene::Project | QualityScene::Filtered => Tab::Project,
        };
        if kind == QualityScene::Filtered {
            model.filters.toggle(Filter::Warnings);
        }
        self.toggle_tool_window(ToolWindowId::Problems, window, cx);
        self.sync_problems_window();
        self.problems_window.model.tree_mut().move_selection(1);
    }

    pub fn quality_scene_ready(&self, kind: QualityScene) -> bool {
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
            }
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
