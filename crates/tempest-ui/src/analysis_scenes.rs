use crate::{
    foundation::Foundation,
    state::{
        actions::ActionId,
        analysis::{Level, SYNTAX_SERVER},
        code_style::{
            self, CodeStyle, EslintInput, ImportPathStyle, Inputs, PrettierInput, PrettierValues,
            Quotes,
        },
        diagnostics::{Diagnostic, Severity},
        dock::ToolWindowId,
        documents::Document,
        lsp::InlayHint,
        problems_window::Tab,
        project_problems::{ProjectProblems, Status},
        scenes::AnalysisScene,
        server_memory::DEFAULT_MB,
        settings::Settings,
        settings_dialog::Page,
    },
};
use gpui::{Context, EntityInputHandler, Window};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tempest_lsp::{
    inlay_hints::Kind,
    lifecycle::{Encoding, ServerId, State},
    memory::{Member, Sample},
};
use tempest_project::editorconfig::{EditorConfig, IndentSize, Source, Sources};
use tempest_text::{EditCommand, EditKind};

const LEVEL_FILE: &str = "src/analysis/level.ts";
const QUIET_FILE: &str = "src/analysis/quiet.ts";
const TYPESCRIPT: ServerId = ServerId(1);

impl Foundation {
    pub fn prepare_analysis_scene_driver(
        &mut self,
        scene: Option<AnalysisScene>,
        cx: &mut Context<Self>,
    ) {
        self.freeze_server_memory_for_driver();
        let Some(scene) = scene else {
            self.hide_highlighting_widget_for_driver();
            return;
        };
        // Analysis scenes use fixed snapshots. Suppress live tools before the
        // driver answers folder trust or opens a document.
        self.lsp_shutdown_started = true;
        self.settings.eslint_enabled = false;
        self.settings.project_errors = scene == AnalysisScene::ProjectErrorsRefresh;
        self.set_power_save(self.settings.project_errors, cx);
        if matches!(
            scene,
            AnalysisScene::CodeStyle | AnalysisScene::CodeStyleUnread
        ) {
            self.freeze_code_style_for_driver();
        }
    }

    pub fn arrange_analysis_scene(
        &mut self,
        scene: AnalysisScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.analysis_scene_path(scene) else {
            return;
        };
        if !self
            .documents
            .active()
            .is_some_and(|doc| doc.matches_file_path(&path))
        {
            self.open_document(path, cx);
            return;
        }
        if !self.documents_ready() || !self.active_syntax_ready() {
            return;
        }

        if !self.document_scene_ready {
            let id = self.documents.active.unwrap();
            self.focus_editor(window, cx);
            match scene {
                AnalysisScene::SyntaxOnly | AnalysisScene::LevelNone => {
                    let doc = self.documents.active().unwrap();
                    let text = doc.buffer.as_ref().unwrap().to_string();
                    let call = text.find("formatReading(18").expect("scene fixture call");
                    let close = call + text[call..].find(");").expect("scene fixture close");
                    self.select_at(close, false, false, cx);
                    self.edit(EditCommand::Delete, EditKind::Isolated, cx);
                    seed_typescript(
                        self.documents.get_mut(id).unwrap(),
                        call..call + "formatReading".len(),
                    );
                    self.set_highlighting_level(
                        if scene == AnalysisScene::SyntaxOnly {
                            Level::Syntax
                        } else {
                            Level::None
                        },
                        cx,
                    );
                }
                AnalysisScene::PowerSave => {
                    let doc = self.documents.get_mut(id).unwrap();
                    let buffer = doc.buffer.as_ref().unwrap();
                    let argument = buffer
                        .to_string()
                        .find("28")
                        .expect("scene fixture argument");
                    doc.inlay_hints.replace(
                        0..buffer.len_bytes(),
                        vec![InlayHint {
                            byte: argument,
                            label: "temperature:".into(),
                            kind: Kind::Parameter,
                            padding_left: false,
                            padding_right: true,
                        }],
                    );
                    seed_typescript(doc, argument..argument + 2);
                    self.set_power_save(true, cx);
                }
                AnalysisScene::ProjectErrorsRefresh => {
                    self.sync_project_errors(cx);
                    let report = vec![tempest_format::TscDiagnostic {
                        location: Some(tempest_format::TscLocation {
                            path: self
                                .canonical_file_operation_root
                                .as_ref()
                                .unwrap()
                                .join(LEVEL_FILE),
                            line: 5,
                            column: 38,
                        }),
                        code: "TS2322".into(),
                        message: "Type 'string' is not assignable to type 'number'.".into(),
                    }];
                    let project = &mut self.code_quality.project;
                    project.raw_problems = ProjectProblems::group(report);
                    project
                        .problems
                        .replace_grouped(project.raw_problems.clone());
                    project.problems.status = Status::Done;
                    self.problems_window.model.tab = Tab::Project;
                    if !self.problems_window_showing() {
                        self.toggle_tool_window(ToolWindowId::Problems, window, cx);
                    }
                    self.sync_problems_window();
                }
                AnalysisScene::MemoryStatus => {
                    self.set_power_save(true, cx);
                    self.seed_analysis_memory(412);
                }
                AnalysisScene::MemoryWarning => self.seed_analysis_memory(3648),
                AnalysisScene::ServerMenu => self.seed_analysis_memory(412),
                AnalysisScene::OutOfMemory | AnalysisScene::OutOfMemoryMenu => {
                    self.seed_server_out_of_memory(4096, 32768);
                }
                AnalysisScene::OutOfMemoryLargest => self.seed_server_out_of_memory(16384, 32768),
                AnalysisScene::ServerSettings
                | AnalysisScene::ServerSettingsAuto
                | AnalysisScene::ServerSettingsTelex => {
                    let limit = if scene == AnalysisScene::ServerSettingsAuto {
                        0
                    } else {
                        DEFAULT_MB
                    };
                    self.settings.typescript_max_memory = limit;
                    self.server_memory.override_mb = None;
                    self.seed_analysis_memory(412);
                    self.server_memory.running_limit_mb = Some(limit);
                    self.open_settings_dialog(Page::TypeScriptServer, window, cx);
                    if scene == AnalysisScene::ServerSettingsTelex {
                        self.replace_and_mark_text_in_range(Some(0..4), "tiếng", None, window, cx);
                    }
                }
                AnalysisScene::CodeStyle | AnalysisScene::CodeStyleUnread => {
                    let root = self.canonical_file_operation_root.as_deref().unwrap();
                    let style = code_style_scene(scene, root, &self.settings);
                    self.documents.get_mut(id).unwrap().code_style = Some(Arc::new(style));
                    self.open_settings_dialog(Page::CodeStyle, window, cx);
                }
                AnalysisScene::LevelMenu => {}
            }
            self.flush_analysis();
            self.document_scene_ready = true;
            self.hold_scene_caret(cx);
            cx.notify();
        }
        if scene == AnalysisScene::LevelMenu && self.menu.is_none() {
            self.toggle_highlighting_menu(cx);
            if let Some(menu) = &mut self.menu {
                menu.animate = false;
            }
        }
        if matches!(
            scene,
            AnalysisScene::ServerMenu | AnalysisScene::OutOfMemoryMenu
        ) && self.menu.is_none()
        {
            self.toggle_typescript_server_menu(cx);
            if let Some(menu) = &mut self.menu {
                menu.animate = false;
            }
        }
    }

    pub fn analysis_scene_ready(&self, scene: AnalysisScene) -> bool {
        let Some(path) = self.analysis_scene_path(scene) else {
            return false;
        };
        let Some(doc) = self
            .documents
            .active()
            .filter(|doc| doc.matches_file_path(&path))
        else {
            return false;
        };
        if !self.document_scene_ready
            || !self.syntax_errors_settled()
            || !self.inlay_hints_settled()
        {
            return false;
        }
        let showing = &doc.diagnostics.entries;
        let held = &doc.held.entries;
        let type_error_held = held.iter().any(|row| row.server == TYPESCRIPT);
        match scene {
            AnalysisScene::LevelMenu => {
                self.highlighting_level() == Some(Level::All)
                    && self
                        .menu
                        .as_ref()
                        .filter(|menu| !menu.animate)
                        .and_then(|menu| menu.state.levels.first())
                        .is_some_and(|level| {
                            let rows = &level.rows;
                            rows.iter().any(|row| {
                                row.action == Some(ActionId::HighlightAllProblems)
                                    && row.annotation == Some("✓")
                            }) && rows
                                .iter()
                                .any(|row| row.action == Some(ActionId::TogglePowerSave))
                        })
            }
            AnalysisScene::SyntaxOnly => {
                self.highlighting_level() == Some(Level::Syntax)
                    && type_error_held
                    && showing.len() == 1
                    && showing[0].server == SYNTAX_SERVER
            }
            AnalysisScene::LevelNone => {
                self.highlighting_level() == Some(Level::None)
                    && type_error_held
                    && held.iter().any(|row| row.server == SYNTAX_SERVER)
                    && showing.is_empty()
            }
            AnalysisScene::PowerSave => {
                self.power_save()
                    && self.highlighting_level() == Some(Level::All)
                    && type_error_held
                    && showing.is_empty()
                    && doc.inlay_hints.snapshot().is_empty()
            }
            AnalysisScene::ProjectErrorsRefresh => {
                self.power_save()
                    && self.project_errors_available()
                    && self.problems_window_showing()
                    && self.problems_window.model.tab == Tab::Project
                    && !self.problems_window.model.tree().is_empty()
                    && self.code_quality.project.problems.status == Status::Done
            }
            AnalysisScene::MemoryStatus => {
                self.power_save()
                    && self.highlighting_level() == Some(Level::All)
                    && (!cfg!(target_os = "macos")
                        || self
                            .visible_server_memory()
                            .is_some_and(|reading| reading.text == "410 MB"))
            }
            AnalysisScene::MemoryWarning => {
                !cfg!(target_os = "macos")
                    || self
                        .visible_server_memory()
                        .is_some_and(|reading| reading.warning && reading.text == "3.6 GB")
            }
            AnalysisScene::ServerMenu => self.menu.as_ref().is_some_and(|menu| {
                !menu.animate
                    && menu.state.levels[0]
                        .rows
                        .iter()
                        .any(|row| row.action == Some(ActionId::RestartLanguageServer))
            }),
            AnalysisScene::OutOfMemory => self.next_server_memory_limit() == Some(6144),
            AnalysisScene::OutOfMemoryMenu => {
                self.next_server_memory_limit() == Some(6144)
                    && self.menu.as_ref().is_some_and(|menu| {
                        !menu.animate
                            && menu.state.levels[0].rows.iter().map(|row| row.action).eq([
                                Some(ActionId::RestartServerWithMoreMemory),
                                Some(ActionId::RestartLanguageServer),
                                Some(ActionId::TypeScriptServerSettings),
                            ])
                    })
            }
            AnalysisScene::OutOfMemoryLargest => {
                self.out_of_memory_message().is_some() && self.next_server_memory_limit().is_none()
            }
            AnalysisScene::ServerSettings
            | AnalysisScene::ServerSettingsAuto
            | AnalysisScene::ServerSettingsTelex => {
                self.server_memory.frozen == Some(true)
                    && (!cfg!(target_os = "macos")
                        || self
                            .visible_server_memory()
                            .is_some_and(|reading| reading.text == "410 MB"))
                    && self.settings_dialog.as_ref().is_some_and(|dialog| {
                        dialog.page == Page::TypeScriptServer
                            && match scene {
                                AnalysisScene::ServerSettings => {
                                    !dialog.auto && dialog.memory.text() == "4096"
                                }
                                AnalysisScene::ServerSettingsAuto => {
                                    dialog.auto && dialog.memory.text().is_empty()
                                }
                                AnalysisScene::ServerSettingsTelex => dialog
                                    .memory
                                    .composition()
                                    .is_some_and(|mark| mark.text == "tiếng"),
                                _ => unreachable!(),
                            }
                    })
            }
            AnalysisScene::CodeStyle | AnalysisScene::CodeStyleUnread => {
                self.code_style_settled()
                    && self.server_trust() == Some(scene == AnalysisScene::CodeStyle)
                    && self
                        .settings_dialog
                        .as_ref()
                        .is_some_and(|dialog| dialog.page == Page::CodeStyle)
                    && doc.code_style.as_ref().is_some_and(|style| {
                        style.unread.is_some() == (scene == AnalysisScene::CodeStyleUnread)
                    })
            }
        }
    }

    fn analysis_scene_path(&self, scene: AnalysisScene) -> Option<PathBuf> {
        let file = match scene {
            AnalysisScene::LevelMenu | AnalysisScene::SyntaxOnly | AnalysisScene::LevelNone => {
                LEVEL_FILE
            }
            AnalysisScene::PowerSave | AnalysisScene::ProjectErrorsRefresh => QUIET_FILE,
            AnalysisScene::MemoryStatus
            | AnalysisScene::MemoryWarning
            | AnalysisScene::ServerMenu => QUIET_FILE,
            AnalysisScene::OutOfMemory
            | AnalysisScene::OutOfMemoryMenu
            | AnalysisScene::OutOfMemoryLargest => QUIET_FILE,
            AnalysisScene::ServerSettings
            | AnalysisScene::ServerSettingsAuto
            | AnalysisScene::ServerSettingsTelex => QUIET_FILE,
            AnalysisScene::CodeStyle | AnalysisScene::CodeStyleUnread => QUIET_FILE,
        };
        Some(self.canonical_file_operation_root.as_ref()?.join(file))
    }

    fn seed_analysis_memory(&mut self, total_mb: u64) {
        use crate::state::server_memory::readout;

        self.lsp_status.state = Some(State::Ready {
            encoding: Encoding::Utf16,
            generation: 1,
        });
        self.lsp_status.typescript = Some(("5.9.3".into(), "bundled".into()));
        let sample = Sample {
            leader: 1,
            members: vec![
                Member {
                    pid: 1,
                    resident_bytes: 64 * 1024 * 1024,
                    footprint_bytes: 0,
                },
                Member {
                    pid: 2,
                    resident_bytes: (total_mb - 64) * 1024 * 1024,
                    footprint_bytes: 0,
                },
            ],
        };
        self.seed_server_memory(Some(readout(&sample, DEFAULT_MB)));
    }
}

fn code_style_scene(scene: AnalysisScene, root: &Path, settings: &Settings) -> CodeStyle {
    let trusted = scene == AnalysisScene::CodeStyle;
    let mut settings = settings.clone();
    if trusted {
        settings.code_style_import_path = ImportPathStyle::Relative;
    } else {
        settings.code_style_quotes = Quotes::Double;
    }
    let editorconfig = (
        EditorConfig {
            indent_size: Some(IndentSize::Columns(4)),
            insert_spaces: Some(true),
            ..EditorConfig::default()
        },
        Sources {
            indent_size: Some(Source {
                file: root.join(".editorconfig"),
                line: Some(3),
            }),
            ..Sources::default()
        },
    );
    let prettier = PrettierInput {
        with_editorconfig: PrettierValues {
            tab_width: Some(4),
            single_quote: Some(true),
            ..PrettierValues::default()
        },
        without_editorconfig: PrettierValues {
            single_quote: Some(true),
            ..PrettierValues::default()
        },
        file: Some(root.join(".prettierrc")),
    };
    let eslint = EslintInput {
        type_imports: Some(true),
        file: Some(root.join("eslint.config.js")),
        ..EslintInput::default()
    };
    code_style::resolve(&Inputs {
        settings: &settings,
        editorconfig: trusted.then_some(&editorconfig),
        tab_width: settings.tab_size,
        prettier: trusted.then_some(&prettier),
        eslint: trusted.then_some(&eslint),
        trusted,
    })
}

fn seed_typescript(doc: &mut Document, range: std::ops::Range<usize>) {
    let row = Diagnostic::local(
        TYPESCRIPT,
        range,
        Severity::Error,
        "typescript",
        Some("2322".into()),
        "Type 'string' is not assignable to type 'number'.".into(),
    );
    let version = doc.version;
    doc.diagnostic_store(TYPESCRIPT)
        .receive_local(TYPESCRIPT, vec![row], version, version);
}

#[cfg(test)]
mod tests {
    use crate::{
        refactor_test_support::Workbench,
        state::{
            scenes::{AnalysisScene, SCENES, Step},
            theme::Appearance,
        },
        theme_adapter::ThemeAdapter,
    };
    use gpui::TestAppContext;
    use std::{path::Path, time::Duration};

    #[gpui::test]
    fn each_built_scene_reaches_idle_with_no_timer_or_request_outstanding(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ts-sample");
        let root = tempfile::tempdir().unwrap();
        for file in [
            "src/session/store.ts",
            "src/analysis/level.ts",
            "src/analysis/quiet.ts",
        ] {
            let path = root.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::copy(fixture.join(file), path).unwrap();
        }
        for scene in SCENES {
            let [Step::ShowShell, Step::MainTree, Step::Analysis(kind)] = *scene.steps else {
                continue;
            };
            let mut work = Workbench::new(root.path(), cx);
            let support = tempfile::tempdir().unwrap();
            work.update(|view, _, cx| {
                view.prepare_analysis_scene_driver(Some(kind), cx);
                view.begin_folder_trust(support.path().to_owned(), cx);
                view.arrange_tree(crate::tree::TreeScene::Main, cx);
            });
            work.settle();
            let trusted = kind != AnalysisScene::CodeStyleUnread;
            work.update(|view, _, cx| view.answer_folder_trust(trusted, cx));
            work.settle();
            assert_eq!(work.read(|view, _| view.server_trust()), Some(trusted));
            assert!(work.read(|view, cx| view.tree_scene_ready(cx)));

            let syntax_delay = work.read(|_, cx| {
                cx.global::<ThemeAdapter>()
                    .scales
                    .motion
                    .syntax_error_delay_ms as u64
            });
            for _ in 0..4 {
                work.update(|view, window, cx| {
                    if !view.analysis_scene_ready(kind) {
                        view.arrange_analysis_scene(kind, window, cx);
                    }
                });
                work.settle();
                work.visual
                    .update(|window, cx| window.simulate_next_frame(cx));
                work.settle();
            }

            if matches!(kind, AnalysisScene::SyntaxOnly | AnalysisScene::LevelNone) {
                assert!(work.read(|view, _| view.active_syntax_ready()));
                assert!(!work.read(|view, _| view.syntax_errors_settled()));
                assert!(!work.read(|view, _| view.analysis_scene_ready(kind)));
                work.visual
                    .executor()
                    .advance_clock(Duration::from_millis(syntax_delay));
                work.settle();
            }

            work.read(|view, _| {
                assert!(
                    view.syntax_errors_settled(),
                    "{}: syntax debounce",
                    scene.name
                );
                assert!(view.inlay_hints_settled(), "{}: inlay work", scene.name);
                assert!(view.lsp_session.is_none(), "{}: live server", scene.name);
                assert!(
                    view.analysis_scene_ready(kind),
                    "{}: readiness (arranged={}, level={:?}, menu={}, dialog={})",
                    scene.name,
                    view.document_scene_ready,
                    view.highlighting_level(),
                    view.menu.is_some(),
                    view.action_context().dialog_open,
                );
            });
            assert!(
                work.bounds("highlighting-level").is_some(),
                "{}",
                scene.name
            );
            if matches!(
                kind,
                AnalysisScene::MemoryStatus
                    | AnalysisScene::MemoryWarning
                    | AnalysisScene::ServerMenu
            ) {
                assert_eq!(
                    work.bounds("status-typescript-memory").is_some(),
                    cfg!(target_os = "macos"),
                    "{}",
                    scene.name,
                );
            }
            match kind {
                AnalysisScene::LevelMenu => {
                    assert!(work.bounds("menu-annotation-0-0").is_some());
                    assert!(work.bounds("menu-row-0-4").is_some());
                }
                AnalysisScene::SyntaxOnly | AnalysisScene::LevelNone => {
                    assert!(work.bounds("highlighting-level-label").is_some());
                }
                AnalysisScene::PowerSave => {
                    assert!(work.bounds("power-save-indicator").is_some());
                    assert!(work.bounds("highlighting-level-label").is_none());
                }
                AnalysisScene::ProjectErrorsRefresh => {
                    assert!(work.bounds("problems-project-paused").is_some());
                    assert!(work.bounds("refresh-project-errors").is_some());
                }
                AnalysisScene::MemoryStatus => {
                    assert!(work.bounds("power-save-indicator").is_some());
                }
                AnalysisScene::ServerMenu => {
                    assert!(work.bounds("menu-row-0-0").is_some());
                }
                AnalysisScene::OutOfMemory | AnalysisScene::OutOfMemoryMenu => {
                    assert!(work.bounds("typescript-out-of-memory").is_some());
                    assert!(work.bounds("restart-server-with-more-memory").is_some());
                    if kind == AnalysisScene::OutOfMemoryMenu {
                        assert!(work.bounds("menu-row-0-0").is_some());
                        assert!(work.bounds("menu-row-0-1").is_some());
                        assert!(work.bounds("menu-row-0-2").is_some());
                    }
                }
                AnalysisScene::OutOfMemoryLargest => {
                    assert!(work.bounds("typescript-out-of-memory").is_some());
                    assert!(work.bounds("typescript-memory-at-cap").is_some());
                    assert!(work.bounds("restart-server-with-more-memory").is_none());
                    assert!(work.bounds("typescript-memory-settings").is_some());
                }
                AnalysisScene::ServerSettings
                | AnalysisScene::ServerSettingsAuto
                | AnalysisScene::ServerSettingsTelex => {
                    for appearance in [Appearance::Dark, Appearance::Light] {
                        work.update(|_, _, cx| cx.set_global(ThemeAdapter::new(appearance)));
                        work.visual.update(|window, cx| {
                            window.refresh();
                            window.draw(cx).clear(cx);
                        });
                        for control in [
                            "settings-memory-field",
                            "settings-memory-automatic",
                            "settings-memory-apply",
                            "settings-typescript-running-limit",
                            "settings-typescript-restart",
                        ] {
                            assert!(work.bounds(control).is_some(), "{}: {control}", scene.name);
                        }
                        assert_eq!(
                            work.bounds("settings-typescript-readout").is_some(),
                            cfg!(target_os = "macos"),
                            "{}",
                            scene.name,
                        );
                        assert!(work.read(|view, _| view.analysis_scene_ready(kind)));
                    }
                }
                AnalysisScene::CodeStyle | AnalysisScene::CodeStyleUnread => {
                    for appearance in [Appearance::Dark, Appearance::Light] {
                        work.update(|_, _, cx| cx.set_global(ThemeAdapter::new(appearance)));
                        work.visual.update(|window, cx| {
                            window.refresh();
                            window.draw(cx).clear(cx);
                        });
                        let page = work.read(|view, _| {
                            assert!(view.analysis_scene_ready(kind));
                            assert!(view.code_style_settled());
                            assert!(view.text_target().is_none());
                            view.code_style_page_data()
                        });
                        assert_eq!(page.rows.len(), 10);
                        assert!(!page.refreshing);
                        for row in page.rows {
                            assert!(
                                work.bounds(row.label).is_some(),
                                "{}: {}",
                                scene.name,
                                row.label
                            );
                        }
                        assert_eq!(work.bounds("code-style-unread").is_some(), !trusted);
                    }
                }
                _ => {}
            }
        }
    }

    #[gpui::test]
    fn a_code_style_scene_is_not_ready_before_its_file_opens(cx: &mut TestAppContext) {
        let project = tempfile::tempdir().unwrap();
        let mut work = Workbench::new(project.path(), cx);
        work.update(|view, window, cx| {
            view.arrange_analysis_scene(AnalysisScene::CodeStyle, window, cx);
        });
        work.settle();
        assert!(!work.read(|view, _| view.analysis_scene_ready(AnalysisScene::CodeStyle)));
    }
}
