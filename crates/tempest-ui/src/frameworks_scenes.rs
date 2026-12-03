use crate::{
    foundation::Foundation,
    state::{frameworks_scenes::FrameworksScene, settings_dialog::Page},
};
use gpui::{Context, Window};
use tempest_lsp::{
    lifecycle::State,
    web::{self, ServerKind},
};

impl Foundation {
    pub fn prepare_frameworks_scene_driver(&mut self) {
        self.prepare_web_scene_driver();
    }

    pub fn arrange_frameworks_scene(
        &mut self,
        scene: FrameworksScene,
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
        } else if self.web_document_ready(scene.file()) {
            self.arrange_framework_server_scene(scene, window, cx);
        }
    }

    pub fn frameworks_scene_ready(&self, scene: FrameworksScene) -> bool {
        self.web_document_ready(scene.file())
            && self
                .documents
                .active()
                .is_some_and(|doc| doc.syntax.blocks(doc.version).is_some())
            && match scene {
                FrameworksScene::VueStatusNotInstalled | FrameworksScene::VueStatusUntrusted => {
                    self.web_language_server_menu_visible()
                }
                FrameworksScene::SettingsFrameworks => self
                    .settings_dialog
                    .as_ref()
                    .is_some_and(|dialog| dialog.page == Page::Frameworks),
                _ => true,
            }
    }
}

impl Foundation {
    fn arrange_framework_server_scene(
        &mut self,
        scene: FrameworksScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match scene {
            FrameworksScene::VueStatusNotInstalled | FrameworksScene::VueStatusUntrusted
                if !self.web_language_server_menu_visible() =>
            {
                if self.web_lsp.scene_status.is_none() {
                    let reason = if scene == FrameworksScene::VueStatusUntrusted {
                        "Vue language server requires a trusted folder"
                    } else {
                        web::install_hint(ServerKind::Vue).unwrap()
                    };
                    self.web_lsp.scene_status =
                        Some((ServerKind::Vue, State::NotFound(reason.into())));
                    cx.notify();
                    return;
                }
                self.toggle_web_language_server_menu(cx);
                if let Some(menu) = &mut self.menu {
                    menu.animate = false;
                }
            }
            FrameworksScene::SettingsFrameworks if self.settings_dialog.is_none() => {
                self.open_settings_dialog(Page::Frameworks, window, cx);
                self.hold_scene_caret(cx);
            }
            _ => {}
        }
    }
}
