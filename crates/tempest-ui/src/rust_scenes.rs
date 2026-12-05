use crate::{foundation::Foundation, state::rust_scenes::RustScene};
use gpui::{Context, Window};
use std::ffi::OsString;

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
    }

    pub fn rust_scene_ready(&self, scene: RustScene) -> bool {
        self.web_document_ready(scene.file())
            && self.scene_caret_held()
            && self.completion_requests_settled()
            && self.hover_request.is_none()
            && (scene != RustScene::ServerLive || self.web_lsp_settled())
    }
}
