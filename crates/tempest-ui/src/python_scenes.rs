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
                PythonScene::InterpreterPicker
                | PythonScene::UvNotSynced
                | PythonScene::ServerMissing => {
                    self.arrange_python_picker(scene, cx);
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
                PythonScene::InterpreterPicker
                | PythonScene::UvNotSynced
                | PythonScene::ServerMissing => self.python_interpreter_menu_visible(),
            }
    }
}

impl Foundation {
    fn arrange_python_picker(&mut self, scene: PythonScene, cx: &mut Context<Self>) {
        use tempest_python::detect::{Interpreter, Source, Unavailable};
        if self.python_interpreter_menu_visible() {
            return;
        }
        let root = self.project_root.as_ref().unwrap();
        let system = Interpreter {
            source: Source::System,
            path: Some("/usr/bin/python3".into()),
            version: Some("3.12".into()),
            unavailable: None,
        };
        let entries = match scene {
            PythonScene::InterpreterPicker => [
                (".venv", Source::DotVenv),
                ("venv", Source::Venv),
                (".cache/poetry", Source::Poetry),
                (".conda", Source::Conda),
            ]
            .into_iter()
            .map(|(directory, source)| Interpreter {
                source,
                path: Some(root.join(directory).join("bin/python")),
                version: Some("3.12".into()),
                unavailable: None,
            })
            .chain(Some(system))
            .collect(),
            PythonScene::UvNotSynced => vec![
                Interpreter {
                    source: Source::Uv,
                    path: None,
                    version: None,
                    unavailable: Some(Unavailable {
                        reason: "uv environment not created",
                        repair: "uv sync".into(),
                    }),
                },
                system,
            ],
            PythonScene::ServerMissing => {
                use tempest_lsp::{lifecycle::State, python::MISSING, web::ServerKind};
                self.web_lsp.scene_status =
                    Some((ServerKind::Python, State::NotFound(MISSING.into())));
                vec![Interpreter {
                    source: Source::DotVenv,
                    path: Some(root.join(".venv/bin/python")),
                    version: Some("3.12".into()),
                    unavailable: None,
                }]
            }
            PythonScene::Editor => return,
        };
        self.python.model.replace(entries);
        let anchor = self.python.widget.bounds.get();
        if anchor.width > 0. {
            self.toggle_python_interpreter_menu(anchor, cx);
            if let Some(menu) = self.menu.as_mut() {
                menu.animate = false;
            }
        } else {
            cx.notify();
        }
    }
}

fn method_header(buffer: &Buffer) -> Option<(usize, usize)> {
    let caret = buffer.serialize().find("def baseline(")?;
    Some((buffer.byte_to_line(caret), caret))
}
