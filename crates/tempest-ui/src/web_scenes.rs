use crate::{foundation::Foundation, state::web_scenes::WebScene};
use gpui::{Context, Window};
use std::path::PathBuf;

impl Foundation {
    pub fn prepare_web_scene_driver(&mut self) {
        self.lsp_shutdown_started = true;
        self.settings.eslint_enabled = false;
    }

    pub fn arrange_web_scene(
        &mut self,
        scene: WebScene,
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
            self.hold_scene_caret(cx);
        }
    }

    pub fn web_scene_ready(&self, scene: WebScene) -> bool {
        self.web_document_ready(scene.file())
    }

    pub(crate) fn web_document_ready(&self, file: &str) -> bool {
        self.documents.active().is_some_and(|doc| {
            self.web_document_path(file)
                .is_some_and(|path| doc.matches_file_path(&path))
                && doc.buffer.is_some()
                && self.active_syntax_ready()
                && !doc.syntax.spans.is_empty()
        })
    }

    pub(crate) fn web_document_path(&self, file: &str) -> Option<PathBuf> {
        self.canonical_file_operation_root
            .as_ref()
            .map(|root| root.join(file))
    }
}
