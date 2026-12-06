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
                PythonScene::RuffDiagnostics => self.arrange_ruff_diagnostics(cx),
                PythonScene::Tests => self.arrange_pytest_results(window, cx),
                PythonScene::Structure
                | PythonScene::TomlStructure
                | PythonScene::YamlStructure
                | PythonScene::MarkdownStructure => {
                    if let Some(anchor) = scene.structure_anchor()
                        && let Some(doc) = self.documents.active()
                        && let Some(buffer) = &doc.buffer
                        && let Ok(source) = buffer.slice(0..buffer.len_bytes())
                        && let Some(caret) = source.to_string().find(anchor)
                        && doc.selections.selections[0].head != caret
                    {
                        self.select_at(caret, false, false, cx);
                    }
                    let id = crate::state::dock::ToolWindowId::Structure;
                    if !self.dock.showing(id) {
                        self.show_tool_window(id, window, cx);
                    }
                    self.hold_scene_caret(cx);
                }
                PythonScene::DebugHint => self.arrange_python_debug_hint(cx),
                PythonScene::DebugLive => {
                    if self.can_debug_selected() && self.debug.controller.failure.is_none() {
                        self.debug_selected(window, cx);
                    }
                }
                PythonScene::RunDialog => {
                    self.arrange_python_run_dialog(window, cx);
                    self.hold_scene_caret(cx);
                }
                PythonScene::Settings => self.arrange_python_settings_scene(window, cx),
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
                        && self.breadcrumb_path_ready("baseline")
                }),
                PythonScene::InterpreterPicker
                | PythonScene::UvNotSynced
                | PythonScene::ServerMissing => self.python_interpreter_menu_visible(),
                PythonScene::RuffDiagnostics => self
                    .intentions
                    .as_ref()
                    .is_some_and(|popup| popup.refactor_scene_ready() && popup.list.loaded),
                PythonScene::Tests => {
                    self.dock.showing(crate::state::dock::ToolWindowId::Tests)
                        && !self.tests.state.running
                        && self.tests.state.last.is_some()
                        && self.tests.state.visible_rows().len() >= 9
                }
                PythonScene::Structure
                | PythonScene::TomlStructure
                | PythonScene::YamlStructure
                | PythonScene::MarkdownStructure => {
                    self.dock
                        .showing(crate::state::dock::ToolWindowId::Structure)
                        && self.structure_presentation_ready()
                        && scene.structure_anchor().is_none_or(|anchor| {
                            self.breadcrumbs_visible() && self.breadcrumb_path_ready(anchor)
                        })
                }
                PythonScene::DebugHint => {
                    self.python_interpreter_menu_visible()
                        && self.debug_disabled_reason() == Some(crate::python_debug::MISSING)
                }
                PythonScene::DebugLive => self.debug.controller.live(),
                PythonScene::RunDialog => {
                    self.input.line_bounds.is_some()
                        && self
                            .run_dialog
                            .as_ref()
                            .and_then(|form| form.model.current())
                            .is_some_and(|draft| {
                                use crate::state::run_dialog::Field;
                                draft.python_run().is_some_and(|run| run.module)
                                    && draft.text(Field::PythonEntry) == "app"
                            })
                }
                PythonScene::Settings => {
                    self.settings_dialog.as_ref().is_some_and(|dialog| {
                        dialog.page == crate::state::settings_dialog::Page::Python
                    }) && self.settings_sidebar_revealed()
                        && self.input.line_bounds.is_some()
                }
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
            PythonScene::RuffDiagnostics => return,
            PythonScene::Tests => return,
            PythonScene::Structure => return,
            PythonScene::DebugHint | PythonScene::DebugLive => return,
            PythonScene::RunDialog => return,
            PythonScene::Settings => return,
            PythonScene::TomlStructure
            | PythonScene::YamlStructure
            | PythonScene::MarkdownStructure => return,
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

impl Foundation {
    fn arrange_python_debug_hint(&mut self, cx: &mut Context<Self>) {
        use tempest_python::detect::{Interpreter, Source};
        use tempest_run::{PythonEntry, PythonLauncher, PythonRun, RunConfiguration, Target};

        let root = self.project_root.as_ref().unwrap();
        let path = root.join(".venv/bin/python");
        self.python.debugpy.insert(path.clone(), false);
        self.python.model.replace(vec![Interpreter {
            source: Source::Uv,
            path: Some(path),
            version: Some("3.12".into()),
            unavailable: None,
        }]);
        self.run_configs.saved = vec![RunConfiguration {
            name: "App".into(),
            target: Target::Python(Box::new(PythonRun {
                entry: PythonEntry::Module("app".into()),
                args: Vec::new(),
                cwd: self
                    .canonical_file_operation_root
                    .as_ref()
                    .unwrap_or(root)
                    .join("src"),
                launcher: PythonLauncher::Uv,
                interpreter: None,
            })),
        }];
        self.run_configs
            .select_matching(|entry| entry.name == "App");
        self.recheck_run_selection();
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

impl Foundation {
    fn arrange_ruff_diagnostics(&mut self, cx: &mut Context<Self>) {
        use tempest_lsp::{
            code_action::Action,
            diagnostics::{Batch, Diagnostic},
            lifecycle::{Encoding, ServerId},
            sync::{Range, key_to_uri},
        };
        if self.intentions.is_some() {
            return;
        }
        let Some(doc) = self.documents.active() else {
            return;
        };
        let (Some(buffer), Some(key)) = (doc.server_snapshot(), doc.key().cloned()) else {
            return;
        };
        let Some(import) = buffer.serialize().find("import os") else {
            return;
        };
        let caret = import + "import ".len();
        let id = doc.id;
        let version = doc.version;
        let uri = key_to_uri(&key).unwrap();
        self.select_at(caret, false, false, cx);
        self.receive_diagnostics(
            key,
            Batch {
                server: ServerId(u64::MAX),
                uri,
                version: None,
                diagnostics: vec![Diagnostic {
                    range: Range {
                        start: Encoding::Utf8.position(&buffer, caret),
                        end: Encoding::Utf8.position(&buffer, caret + "os".len()),
                    },
                    severity: Some(2),
                    code: Some("F401".into()),
                    source: Some("Ruff".into()),
                    message: "`os` imported but unused".into(),
                    tags: Vec::new(),
                    data: None,
                }],
            },
            version,
            buffer,
            Encoding::Utf8,
        );
        self.intentions = Some(crate::intentions::IntentionsPopup::new(
            id,
            caret,
            cx.global::<crate::theme_adapter::ThemeAdapter>()
                .scales
                .metric
                .picker_max_rows as usize,
        ));
        self.adopt_intentions(
            vec![Action {
                title: "Remove unused import".into(),
                kind: Some("quickfix".into()),
                preferred: false,
                edit: None,
                command: None,
                raw: serde_json::Value::Null.into(),
            }],
            cx,
        );
        self.hold_scene_caret(cx);
    }
}

impl Foundation {
    fn arrange_pytest_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::state::{dock::ToolWindowId, test_runs::LastRun};
        use tempest_test::{
            Failure, FileReport, Location, Report, RunnerKind, Scope, Status, TestEvent,
            TestReport, pytest,
        };

        if self.tests.state.last.is_some() {
            return;
        }
        let doc = self.documents.active().unwrap();
        let file = doc.key().unwrap().path().to_owned();
        let root = self.canonical_file_operation_root.clone().unwrap();
        let source = doc.buffer.as_ref().unwrap().serialize();
        let line = source
            .lines()
            .position(|line| line.trim_start().starts_with("def test_scale("))
            .unwrap() as u32
            + 1;
        self.tests.state.expect_listing(&file, doc.version);
        self.tests
            .state
            .set_listed(&file, doc.version, pytest::list_tests(&file, &source));
        self.tests.last_runner = Some(RunnerKind::Pytest);
        let epoch = self.tests.state.begin(LastRun {
            package_dir: root,
            scope: Scope::File(file.clone()),
            options: Default::default(),
            coverage: false,
        });
        let cases = [
            ("[1-2]", Status::Passed),
            ("[2-4]", Status::Passed),
            ("[3-7]", Status::Failed),
        ];
        let reports = cases
            .into_iter()
            .map(|(case, status)| TestReport {
                names: ["TestModel", "test_scale", case].map(str::to_owned).into(),
                status,
                line: Some(line),
                duration_ms: Some(12),
                failures: (status == Status::Failed)
                    .then(|| Failure {
                        message: "assert 6 == 7".into(),
                        location: Some(Location {
                            file: file.clone(),
                            line: line + 1,
                            column: None,
                        }),
                        stack: Vec::new(),
                    })
                    .into_iter()
                    .collect(),
                projects: Vec::new(),
            })
            .collect();
        self.update_test_run(
            epoch,
            Ok(TestEvent::Completed {
                report: Some(Report {
                    files: vec![FileReport {
                        path: file.clone(),
                        failed: true,
                        message: None,
                        tests: reports,
                    }],
                    partial: true,
                    all_files: false,
                }),
                code: Some(1),
                signal: None,
            }),
            cx,
        );
        let state = &mut self.tests.state;
        state.flush_rows();
        state.visible_rows_mut().select(Some(vec![
            "results".into(),
            file.to_string_lossy().into_owned(),
            "TestModel".into(),
            "test_scale".into(),
            "[3-7]".into(),
        ]));
        self.show_tool_window(ToolWindowId::Tests, window, cx);
        self.hold_scene_caret(cx);
    }
}
