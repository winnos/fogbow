use std::{path::Path, sync::Arc};

use gpui::{Context, Window};

use crate::{
    foundation::Foundation,
    state::{
        actions::ActionId,
        diagnostics::{Diagnostic, Severity},
        git_markers::{ChangeKind, Marker},
        scenes::DebugScene,
    },
};

impl Foundation {
    pub fn arrange_debug_scene(
        &mut self,
        kind: DebugScene,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match kind {
            DebugScene::GutterBreakpoints => self.arrange_gutter_breakpoints(root, window, cx),
        }
    }

    fn arrange_gutter_breakpoints(
        &mut self,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.project_root.as_deref() != Some(root) {
            self.open_project(root.to_owned(), cx);
            window.set_window_title(&crate::project_switch::window_title(root));
        }
        let path = root.join("server.js");
        let Some(doc) = self.documents.active().filter(|doc| doc.path == path) else {
            self.open_document(path, cx);
            return;
        };
        if doc.buffer.is_none() || !self.active_syntax_ready() {
            return;
        }
        let id = doc.id;
        self.focus_editor(window, cx);
        self.select_at(0, false, false, cx);
        self.editor_command(ActionId::Fold, window, cx);
        self.git.marker_root = Some(root.to_owned());
        let doc = self
            .documents
            .get_mut(id)
            .expect("breakpoint scene document");
        if doc.breakpoints.at(0).is_none() {
            doc.breakpoints.toggle(0);
        }
        if doc.breakpoints.at(5).is_none() {
            doc.breakpoints.toggle(5);
            doc.breakpoints.toggle_enabled(5);
        }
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
            range: 9..18,
            severity: Severity::Warning,
            unnecessary: false,
            deprecated: false,
            source: None,
            code: None,
            message: "Check the server configuration.".into(),
        }]);
        doc.diagnostics.revision += 1;
        cx.notify();
    }

    pub fn debug_scene_ready(&self, kind: DebugScene) -> bool {
        match kind {
            DebugScene::GutterBreakpoints => self.documents.active().is_some_and(|doc| {
                doc.path.file_name().is_some_and(|name| name == "server.js")
                    && doc.folds.header(0).is_some()
                    && doc.breakpoints.at(0).is_some_and(|line| line.enabled)
                    && doc.breakpoints.at(5).is_some_and(|line| !line.enabled)
                    && doc.changes.at_row(0).is_some()
                    && self
                        .git
                        .marker_root
                        .as_ref()
                        .is_some_and(|root| doc.path.starts_with(root))
                    && !doc.diagnostics.entries.is_empty()
            }),
        }
    }
}
