use crate::{foundation::Foundation, state::python_scenes::PythonScene};
use gpui::{Context, Window};

impl Foundation {
    pub fn prepare_python_scene_driver(&mut self) {
        self.prepare_web_scene_driver();
    }

    pub fn arrange_python_scene(
        &mut self,
        scene: PythonScene,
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

    pub fn python_scene_ready(&self, scene: PythonScene) -> bool {
        self.web_document_ready(scene.file()) && self.scene_caret_held()
    }
}
