use crate::{foundation::Foundation, state::rust_scenes::RustScene};
use gpui::{Context, Window};
use std::ffi::OsString;
use tempest_lsp::{
    lifecycle::State,
    web::{ServerKind, install_hint},
};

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
        if scene == RustScene::StatusNotInstalled && self.web_document_ready(scene.file()) {
            if self.web_lsp.scene_status.is_none() {
                let hint = install_hint(ServerKind::Rust).expect("Rust install hint");
                self.web_lsp.scene_status = Some((ServerKind::Rust, State::NotFound(hint.into())));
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
    }

    pub fn rust_scene_ready(&self, scene: RustScene) -> bool {
        self.web_document_ready(scene.file())
            && self.scene_caret_held()
            && self.completion_requests_settled()
            && self.hover_request.is_none()
            && (scene != RustScene::ServerLive || self.web_lsp_settled())
            && (scene != RustScene::StatusNotInstalled || self.web_language_server_menu_visible())
    }
}
