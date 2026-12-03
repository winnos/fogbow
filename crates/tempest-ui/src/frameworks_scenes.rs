use crate::{foundation::Foundation, state::frameworks_scenes::FrameworksScene};
use gpui::{Context, Window};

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
        }
    }

    pub fn frameworks_scene_ready(&self, scene: FrameworksScene) -> bool {
        self.web_document_ready(scene.file())
            && self
                .documents
                .active()
                .is_some_and(|doc| doc.syntax.blocks(doc.version).is_some())
    }
}
