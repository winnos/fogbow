use crate::{
    foundation::Foundation,
    state::{actions::ActionId, python_scenes::PythonScene},
};
use gpui::{Context, Window};
use tempest_text::Buffer;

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
            return;
        }
        if self.web_document_ready(scene.file()) {
            match scene {
                PythonScene::Editor => {
                    let doc = self.documents.active().unwrap();
                    if let Some((row, caret)) = method_header(doc.buffer.as_ref().unwrap())
                        && doc.folds.header(row).is_none()
                    {
                        self.select_at(caret, false, false, cx);
                        self.editor_command(ActionId::Fold, window, cx);
                    }
                    self.hold_scene_caret(cx);
                }
            }
        }
    }

    pub fn python_scene_ready(&self, scene: PythonScene) -> bool {
        self.web_document_ready(scene.file())
            && self.scene_caret_held()
            && match scene {
                PythonScene::Editor => self.documents.active().is_some_and(|doc| {
                    method_header(doc.buffer.as_ref().unwrap())
                        .is_some_and(|(row, _)| doc.folds.header(row).is_some())
                }),
            }
    }
}

fn method_header(buffer: &Buffer) -> Option<(usize, usize)> {
    let caret = buffer.serialize().find("def baseline(")?;
    Some((buffer.byte_to_line(caret), caret))
}
