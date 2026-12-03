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
        self.pause_npm_autoload_for_driver();
    }

    pub fn arrange_frameworks_scene(
        &mut self,
        scene: FrameworksScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if scene.watcher_settings() {
            self.arrange_file_watchers_settings_scene(scene, window, cx);
            return;
        }
        if scene.watcher_status() {
            self.arrange_file_watchers_status_scene(scene, window, cx);
            return;
        }
        if matches!(
            scene,
            FrameworksScene::WatchersRunConsole | FrameworksScene::WatchersLive
        ) {
            self.arrange_file_watchers_scene(scene, window, cx);
            return;
        }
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
            if scene.npm_scene() {
                self.arrange_npm_scene(scene, window, cx);
                return;
            }
            if scene.alias_scene() {
                self.arrange_alias_scene(scene, window, cx);
                return;
            }
            self.arrange_framework_server_scene(scene, window, cx);
            self.arrange_vue_feature_scene(scene, window, cx);
            self.arrange_angular_scene(scene, window, cx);
            if scene == FrameworksScene::AngularRunConfigs {
                self.arrange_angular_run_scene(cx);
            }
            self.arrange_svelte_scene(scene, window, cx);
            if scene == FrameworksScene::VueStructure
                && !self
                    .dock
                    .showing(crate::state::dock::ToolWindowId::Structure)
            {
                self.toggle_tool_window(crate::state::dock::ToolWindowId::Structure, window, cx);
                self.hold_scene_caret(cx);
            }
        }
    }

    pub fn frameworks_scene_ready(&self, scene: FrameworksScene) -> bool {
        if scene.npm_scene() {
            return self.web_document_ready(scene.file())
                && self.npm_inlays_ready()
                && match scene {
                    FrameworksScene::NpmHintsHover => {
                        self.hover_documentation.documentation.is_some()
                    }
                    FrameworksScene::NpmUpgradeIntention => self
                        .intentions
                        .as_ref()
                        .is_some_and(|popup| popup.list.selected().is_some()),
                    FrameworksScene::NpmCandidateHover => self.npm_candidate_hover_ready(),
                    FrameworksScene::NpmCandidateFix => {
                        self.intentions.as_ref().is_some_and(|popup| {
                            popup.list.rows.iter().any(|row| {
                                let crate::state::intentions::Row::Action(index) = row else {
                                    return false;
                                };
                                popup
                                    .list
                                    .entry(*index)
                                    .title
                                    .contains(crate::state::npm_hints::LAST_CHECK)
                            })
                        })
                    }
                    _ => true,
                };
        }
        if scene.watcher_settings() {
            return self.file_watchers_settings_scene_ready(scene);
        }
        if scene.watcher_status() {
            return self.web_document_ready(scene.file())
                && self.has_watcher_status()
                && (scene == FrameworksScene::WatchersPaused
                    || self.watcher_status_menu_visible());
        }
        if matches!(
            scene,
            FrameworksScene::WatchersRunConsole | FrameworksScene::WatchersLive
        ) {
            return self.file_watchers_scene_ready(scene);
        }
        self.web_document_ready(scene.file())
            && (matches!(
                scene,
                FrameworksScene::AngularTemplateCompletion
                    | FrameworksScene::AngularInlineTemplateDiagnostics
                    | FrameworksScene::AngularRunConfigs
            ) || scene.alias_scene()
                || self
                    .documents
                    .active()
                    .is_some_and(|doc| doc.syntax.blocks(doc.version).is_some()))
            && match scene {
                FrameworksScene::VueStatusNotInstalled | FrameworksScene::VueStatusUntrusted => {
                    self.web_language_server_menu_visible()
                }
                FrameworksScene::SettingsFrameworks => self
                    .settings_dialog
                    .as_ref()
                    .is_some_and(|dialog| dialog.page == Page::Frameworks),
                FrameworksScene::AliasImportCompletion => {
                    self.json_completion_ready("@/components/", false)
                }
                FrameworksScene::SettingsManualAlias => self
                    .text_target()
                    .is_some_and(|input| input.composition().is_some()),
                FrameworksScene::AliasFindUsages => self.find_window.window.active().is_some_and(|session| {
                    matches!(&session.run.status, crate::state::find_results::Status::Done(summary) if summary.matches > 0)
                }),
                FrameworksScene::AliasProjectErrors => self.problems_window_showing()
                    && self.code_quality.project.alias_notice.is_some(),
                FrameworksScene::VueCompletion => self.json_completion_ready("HelloCard", false),
                FrameworksScene::VueDiagnostics => {
                    self.problems_window_showing()
                        && self.documents.active().is_some_and(|doc| {
                            doc.diagnostics
                                .entries
                                .iter()
                                .any(|entry| entry.message.contains("missingName"))
                        })
                }
                FrameworksScene::VueHover => {
                    self.arrange_hover_scene_ready(false)
                        && self.diagnostic_card_bounds.get().width > 0.
                }
                FrameworksScene::AngularTemplateCompletion => {
                    self.json_completion_ready("hero", false)
                }
                FrameworksScene::AngularInlineTemplateDiagnostics => {
                    self.problems_window_showing()
                        && self.documents.active().is_some_and(|doc| {
                            doc.diagnostics
                                .entries
                                .iter()
                                .any(|entry| entry.message.contains("missingTitle"))
                        })
                }
                FrameworksScene::SvelteCompletion => self.json_completion_ready("count", false),
                FrameworksScene::SvelteDiagnostics => {
                    self.problems_window_showing()
                        && self.documents.active().is_some_and(|doc| {
                            doc.diagnostics
                                .entries
                                .iter()
                                .any(|entry| entry.message.contains("missingCount"))
                        })
                }
                FrameworksScene::SvelteServerLive => self.web_lsp_settled(),
                FrameworksScene::VueStructure => self.structure_presentation_ready(),
                FrameworksScene::AngularRunConfigs => {
                    self.run_selector_scene && self.run_menu_target
                }
                _ => true,
            }
    }
}

impl Foundation {
    pub(crate) fn npm_candidate_hover_ready(&self) -> bool {
        use crate::state::markdown::{Block, Inline};

        self.hover_documentation.documentation.as_ref().is_some_and(|doc| {
            doc.model.blocks.iter().any(|block| {
                matches!(block, Block::Paragraph(spans) if spans.iter().any(|span| {
                    matches!(span, Inline::Text(text) if text.contains(crate::state::npm_hints::LAST_CHECK))
                }))
            })
        })
    }

    fn arrange_npm_scene(
        &mut self,
        scene: FrameworksScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.configure_scene_npm_sources(matches!(
            scene,
            FrameworksScene::NpmCandidateHover | FrameworksScene::NpmCandidateFix
        ));
        self.sync_npm_hints(cx);
        if !self.npm_inlays_ready() || scene == FrameworksScene::NpmHintsInlay {
            return;
        }
        let Some(byte) = self.documents.active().and_then(|doc| {
            doc.buffer
                .as_ref()?
                .to_string()
                .find("^18.2.0")
                .map(|byte| byte + 2)
        }) else {
            return;
        };
        match scene {
            FrameworksScene::NpmHintsHover | FrameworksScene::NpmCandidateHover
                if self.hover_documentation.requested.is_none() =>
            {
                self.select_at(byte, false, false, cx);
                self.show_hover(cx);
            }
            FrameworksScene::NpmUpgradeIntention | FrameworksScene::NpmCandidateFix
                if self.intentions.is_none() =>
            {
                self.focus_editor(window, cx);
                self.select_at(byte, false, false, cx);
                self.open_intentions(window, cx);
            }
            _ => {}
        }
        self.hold_scene_caret(cx);
    }

    fn arrange_file_watchers_status_scene(
        &mut self,
        scene: FrameworksScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::file_watchers::Update;
        use tempest_process::ExitStatus;
        use tempest_watchers::{Failure, RuleFile, WatcherEvent};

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
        if !self.web_document_ready(scene.file()) || !self.watcher_folder_trusted() {
            return;
        }
        if self.file_watchers.state.rules.is_empty() {
            let Some(root) = self.canonical_file_operation_root.clone() else {
                return;
            };
            let Ok(file) = RuleFile::load(&root) else {
                return;
            };
            self.apply_watcher_update(&root, Update::Rules(Ok(file.rules().to_vec())), cx);
            if scene == FrameworksScene::WatchersPaused {
                self.set_power_save(true, cx);
            } else {
                for event in [
                    WatcherEvent::Started {
                        rule: "Compile SCSS".into(),
                        file: Some(path),
                        paths: vec![scene.file().into()],
                    },
                    WatcherEvent::Finished {
                        rule: "Compile SCSS".into(),
                        status: Some(ExitStatus::Code(1)),
                        problems: Vec::new(),
                    },
                    WatcherEvent::Disabled {
                        rule: "Lint".into(),
                        failure: Failure::ProgramNotFound,
                    },
                ] {
                    self.apply_watcher_update(&root, Update::Event(event), cx);
                }
            }
        } else if scene == FrameworksScene::WatchersErrorStatus
            && !self.watcher_status_menu_visible()
        {
            self.toggle_watcher_status_menu(cx);
            if let Some(menu) = &mut self.menu {
                menu.animate = false;
            }
        }
        self.hold_scene_caret(cx);
    }
}

impl Foundation {
    fn arrange_file_watchers_settings_scene(
        &mut self,
        scene: FrameworksScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::state::settings_watchers::{Field, Focus};
        use gpui::EntityInputHandler;
        use tempest_text::{EditCommand, EditKind, Selection, SelectionSet};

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
        if !self.web_document_ready(scene.file()) || self.server_trust() != Some(true) {
            return;
        }
        if self.settings_dialog.is_none() {
            self.open_settings_dialog(Page::FileWatchers, window, cx);
        }
        let Some(settings) = self
            .settings_dialog
            .as_mut()
            .and_then(|dialog| dialog.watchers.as_mut())
        else {
            return;
        };
        if settings.drafts.len() != 2 || scene == FrameworksScene::WatchersSettingsList {
            self.hold_scene_caret(cx);
            return;
        }
        settings.select(0);
        match scene {
            FrameworksScene::WatchersSettingsTelex => {
                settings.focus = Focus::Field(Field::Name);
                let input = settings.input_mut().unwrap();
                let end = input.buffer.len_bytes();
                input.selections = SelectionSet::caret(end);
                self.replace_and_mark_text_in_range(None, " tiếng", None, window, cx);
            }
            FrameworksScene::WatchersSettingsValidation => {
                settings.focus = Focus::Field(Field::Program);
                let input = settings.input_mut().unwrap();
                input.selections = SelectionSet {
                    selections: vec![Selection {
                        anchor: 0,
                        head: input.buffer.len_bytes(),
                    }],
                };
                input.edit(
                    EditCommand::Insert(""),
                    EditKind::Isolated,
                    std::time::Duration::ZERO,
                );
            }
            _ => {}
        }
        self.hold_scene_caret(cx);
    }

    fn file_watchers_settings_scene_ready(&self, scene: FrameworksScene) -> bool {
        let Some(settings) = self
            .settings_dialog
            .as_ref()
            .and_then(|dialog| dialog.watchers.as_ref())
        else {
            return false;
        };
        self.web_document_ready(scene.file())
            && settings.drafts.len() == 2
            && match scene {
                FrameworksScene::WatchersSettingsList => settings.selected.is_none(),
                FrameworksScene::WatchersSettingsEditor => settings.selected().is_some(),
                FrameworksScene::WatchersSettingsTelex => self
                    .text_target()
                    .is_some_and(|input| input.composition().is_some()),
                FrameworksScene::WatchersSettingsValidation => settings.validate().0.is_none(),
                _ => false,
            }
    }
}

impl Foundation {
    fn arrange_file_watchers_scene(
        &mut self,
        scene: FrameworksScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::state::{dock::ToolWindowId, runs::State, terminal::Stream};
        use tempest_process::ExitStatus;
        use tempest_run::Target;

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
        if !self.web_document_ready(scene.file()) {
            return;
        }
        if scene == FrameworksScene::WatchersLive {
            if self.server_trust() == Some(true)
                && !self.file_watchers.state.rules.is_empty()
                && !self.file_watchers.live_save_sent
            {
                self.file_watchers.live_save_sent = true;
                if let Some(id) = self.documents.active {
                    self.save_document(id, cx);
                }
            }
            return;
        }
        let Some(cwd) = self.project_root.clone() else {
            return;
        };
        let id = self.attach_watcher_console(
            "Compile SCSS",
            Target::Command {
                line: "tools/echo-tool.sh $FilePath$ styles/app.css".into(),
                cwd,
            },
            cx.background_executor().now(),
        );
        self.write_watcher_console(id, Stream::Stdout,
            b"Compile SCSS \xc2\xb7 styles/app.scss\r\nChecking styles/app.scss\r\nWrote styles/app.css\r\n\r\nExited 0\r\n");
        self.runs
            .model
            .set_state(id, State::Exited(ExitStatus::Code(0)));
        self.runs.model.activate(id);
        self.show_tool_window(ToolWindowId::Run, window, cx);
        self.hold_scene_caret(cx);
    }

    fn file_watchers_scene_ready(&self, scene: FrameworksScene) -> bool {
        use crate::state::{dock::ToolWindowId, runs::State};
        self.web_document_ready(scene.file())
            && self.runs.model.current().is_some_and(|run| {
                run.console_only
                    && if scene == FrameworksScene::WatchersLive {
                        run.state == State::Running
                    } else {
                        self.dock.showing(ToolWindowId::Run)
                            && matches!(run.state, State::Exited(_))
                    }
            })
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

impl Foundation {
    fn arrange_vue_feature_scene(
        &mut self,
        scene: FrameworksScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::state::{hover::WordKey, lsp::HoverAnswer};
        use tempest_lsp::{
            diagnostics::{Batch, Diagnostic},
            hover::{Markup, MarkupKind},
            lifecycle::{Encoding, ServerId},
            sync::{Range, key_to_uri},
        };

        let doc = self.documents.active().unwrap();
        let text = doc.buffer.as_ref().unwrap().to_string();
        match scene {
            FrameworksScene::VueCompletion
                if doc.completion.showing.is_none() && doc.completion.requesting.is_none() =>
            {
                let byte = text.find("<HelloCard").unwrap() + 1;
                self.focus_editor(window, cx);
                self.select_at(byte, false, false, cx);
                let version = self.documents.active().unwrap().version;
                self.seed_web_completion(
                    crate::web_completion::scene_answer(
                        version,
                        &["HelloCard", "name", "class", "key"],
                        10,
                    ),
                    byte,
                    cx,
                );
            }
            FrameworksScene::VueDiagnostics if !self.problems_window_showing() => {
                let byte = text.find("name=\"name\"").unwrap() + "name=\"".len();
                self.select_at(byte, false, false, cx);
                self.select_at(byte + "name".len(), true, false, cx);
                self.edit(
                    tempest_text::EditCommand::Insert("missingName"),
                    tempest_text::EditKind::Isolated,
                    cx,
                );
                let doc = self.documents.active().unwrap();
                let key = doc.key().unwrap().clone();
                let buffer = doc.buffer.as_ref().unwrap().snapshot();
                let version = doc.version;
                let encoding = Encoding::Utf16;
                let uri = key_to_uri(&key).unwrap();
                self.receive_diagnostics(
                    key,
                    Batch {
                        server: ServerId(1),
                        uri,
                        version: None,
                        diagnostics: vec![Diagnostic {
                            range: Range {
                                start: encoding.position(&buffer, byte),
                                end: encoding.position(&buffer, byte + "missingName".len()),
                            },
                            severity: Some(1),
                            code: Some("2339".into()),
                            source: Some("vue".into()),
                            message: "Property 'missingName' does not exist on this component."
                                .into(),
                            tags: Vec::new(),
                            data: None,
                        }],
                    },
                    version,
                    buffer,
                    encoding,
                );
                self.toggle_tool_window(crate::state::dock::ToolWindowId::Problems, window, cx);
                self.sync_problems_window();
            }
            FrameworksScene::VueHover if !self.diagnostic_hover.shown() => {
                let byte = text.find("<HelloCard").unwrap() + 3;
                self.focus_editor(window, cx);
                self.select_at(byte, false, false, cx);
                let doc = self.documents.active().unwrap();
                let key = WordKey {
                    document: doc.id,
                    version: doc.version,
                    range: byte..byte,
                    selections: doc.selections.clone(),
                };
                let current = self.hover_current(&key).unwrap();
                self.diagnostic_hover.show_at_caret(
                    None,
                    Some(key.clone()),
                    self.input.epoch.elapsed().as_millis() as u64,
                );
                let ticket = self.hover_documentation.slot.begin(&current);
                self.await_hover_answer(key, ticket, async {
                    Some(HoverAnswer {
                        contents: vec![Markup {
                            kind: MarkupKind::Markdown,
                            text: "**HelloCard**\n\nRenders a greeting card for the given name.\n\n```ts\nname: string\n```".into(),
                        }],
                        range: None,
                    })
                }, cx);
            }
            _ => return,
        }
        self.hold_scene_caret(cx);
    }
}

impl Foundation {
    fn arrange_angular_scene(
        &mut self,
        scene: FrameworksScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(
            scene,
            FrameworksScene::AngularTemplateCompletion
                | FrameworksScene::AngularInlineTemplateDiagnostics
        ) {
            return;
        }
        use tempest_lsp::{
            diagnostics::{Batch, Diagnostic},
            lifecycle::{Encoding, ServerId},
            sync::{Range, key_to_uri},
        };
        let doc = self.documents.active().unwrap();
        let text = doc.buffer.as_ref().unwrap().to_string();
        match scene {
            FrameworksScene::AngularTemplateCompletion
                if doc.completion.showing.is_none() && doc.completion.requesting.is_none() =>
            {
                let byte = text.find("hero.name").unwrap();
                self.focus_editor(window, cx);
                self.select_at(byte, false, false, cx);
                self.seed_web_completion(
                    crate::web_completion::scene_answer(
                        self.documents.active().unwrap().version,
                        &["hero", "hero.name", "hero.role", "article"],
                        10,
                    ),
                    byte,
                    cx,
                );
                self.hold_scene_caret(cx);
            }
            FrameworksScene::AngularInlineTemplateDiagnostics
                if !self.problems_window_showing() =>
            {
                let byte = text.find("{{ title }}").unwrap() + 3;
                self.select_at(byte, false, false, cx);
                self.select_at(byte + "title".len(), true, false, cx);
                self.edit(
                    tempest_text::EditCommand::Insert("missingTitle"),
                    tempest_text::EditKind::Isolated,
                    cx,
                );
                let doc = self.documents.active().unwrap();
                let key = doc.key().unwrap().clone();
                let buffer = doc.buffer.as_ref().unwrap().snapshot();
                let version = doc.version;
                let encoding = Encoding::Utf16;
                self.receive_diagnostics(
                    key.clone(),
                    Batch {
                        server: ServerId(1),
                        uri: key_to_uri(&key).unwrap(),
                        version: None,
                        diagnostics: vec![Diagnostic {
                            range: Range {
                                start: encoding.position(&buffer, byte),
                                end: encoding.position(&buffer, byte + "missingTitle".len()),
                            },
                            severity: Some(1),
                            code: Some(2339.into()),
                            source: Some("ngtsc".into()),
                            message:
                                "Property 'missingTitle' does not exist on type 'AppComponent'."
                                    .into(),
                            tags: Vec::new(),
                            data: None,
                        }],
                    },
                    version,
                    buffer,
                    encoding,
                );
                self.toggle_tool_window(crate::state::dock::ToolWindowId::Problems, window, cx);
                self.sync_problems_window();
                self.hold_scene_caret(cx);
            }
            _ => {}
        }
    }
}

impl Foundation {
    fn arrange_svelte_scene(
        &mut self,
        scene: FrameworksScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use tempest_lsp::{
            diagnostics::{Batch, Diagnostic},
            lifecycle::{Encoding, ServerId},
            sync::{Range, key_to_uri},
        };
        if !matches!(
            scene,
            FrameworksScene::SvelteCompletion | FrameworksScene::SvelteDiagnostics
        ) {
            return;
        }
        let doc = self.documents.active().unwrap();
        let source = doc.buffer.as_ref().unwrap().to_string();
        match scene {
            FrameworksScene::SvelteCompletion
                if doc.completion.showing.is_none() && doc.completion.requesting.is_none() =>
            {
                let byte = source.find("let count").unwrap() + "let ".len();
                self.focus_editor(window, cx);
                self.select_at(byte, false, false, cx);
                let version = self.documents.active().unwrap().version;
                self.seed_web_completion(
                    crate::web_completion::scene_answer(version, &["count", "labels", "$state"], 6),
                    byte,
                    cx,
                );
            }
            FrameworksScene::SvelteDiagnostics if !self.problems_window_showing() => {
                let byte = source.find("Count {count}").unwrap() + "Count {".len();
                self.select_at(byte, false, false, cx);
                self.select_at(byte + "count".len(), true, false, cx);
                self.edit(
                    tempest_text::EditCommand::Insert("missingCount"),
                    tempest_text::EditKind::Isolated,
                    cx,
                );
                let doc = self.documents.active().unwrap();
                let key = doc.key().unwrap().clone();
                let buffer = doc.buffer.as_ref().unwrap().snapshot();
                let version = doc.version;
                let encoding = Encoding::Utf16;
                self.receive_diagnostics(
                    key.clone(),
                    Batch {
                        server: ServerId(1),
                        uri: key_to_uri(&key).unwrap(),
                        version: None,
                        diagnostics: vec![Diagnostic {
                            range: Range {
                                start: encoding.position(&buffer, byte),
                                end: encoding.position(&buffer, byte + "missingCount".len()),
                            },
                            severity: Some(1),
                            code: Some(2304.into()),
                            source: Some("svelte".into()),
                            message: "Cannot find name 'missingCount'.".into(),
                            tags: Vec::new(),
                            data: None,
                        }],
                    },
                    version,
                    buffer,
                    encoding,
                );
                self.toggle_tool_window(crate::state::dock::ToolWindowId::Problems, window, cx);
                self.sync_problems_window();
            }
            _ => return,
        }
        self.hold_scene_caret(cx);
    }
}

impl Foundation {
    fn arrange_alias_scene(
        &mut self,
        scene: FrameworksScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use gpui::EntityInputHandler;

        match scene {
            FrameworksScene::SettingsFrameworks | FrameworksScene::SettingsManualAlias => {
                if self.settings_dialog.is_none() {
                    self.open_settings_dialog(Page::Frameworks, window, cx);
                }
                if scene == FrameworksScene::SettingsManualAlias
                    && self.server_trust() == Some(true)
                {
                    self.settings_dialog.as_mut().unwrap().alias_manual = true;
                    self.alias_settings_scroll.scroll_to_bottom();
                    self.replace_and_mark_text_in_range(
                        None,
                        "config/custom.vite.config.ts",
                        None,
                        window,
                        cx,
                    );
                }
            }
            FrameworksScene::AliasImportCompletion => {
                let Some(doc) = self.documents.active() else {
                    return;
                };
                if doc.completion.showing.is_some() || doc.completion.requesting.is_some() {
                    return;
                }
                let Some(caret) = doc
                    .buffer
                    .as_ref()
                    .and_then(|buffer| buffer.to_string().find("@/comp"))
                else {
                    return;
                };
                self.select_at(caret + "@/comp".len(), false, false, cx);
                self.trigger_completion(cx);
            }
            FrameworksScene::AliasFindUsages => {
                if self.find_window.window.active().is_none() {
                    self.arrange_alias_usages(window, cx);
                }
            }
            FrameworksScene::AliasProjectErrors => {
                if self.code_quality.project.alias_notice.is_none() {
                    self.arrange_alias_project_errors(window, cx);
                }
            }
            _ => {}
        }
        self.hold_scene_caret(cx);
    }
}

impl Foundation {
    fn arrange_alias_usages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::state::find_usages::{Scope, UsageQuery};
        use tempest_lsp::lifecycle::Encoding;

        let Some(project) = self.alias_project() else {
            return;
        };
        let Some(document) = self.documents.active() else {
            return;
        };
        let Some(origin) = document.key().cloned() else {
            return;
        };
        let symbol = "Button";
        let Some(byte) = document
            .buffer
            .as_ref()
            .and_then(|buffer| buffer.to_string().find(symbol))
        else {
            return;
        };
        self.select_at(byte, false, false, cx);
        let query = UsageQuery {
            origin,
            symbol: symbol.into(),
            byte,
            scope: Scope::AllPlaces,
        };
        let (targets, _) = project.usage_targets(
            &query,
            &Default::default(),
            Encoding::Utf16,
            &std::sync::atomic::AtomicBool::new(false),
        );
        self.arrange_usages_answer(query, &project.root, targets, window, cx);
    }

    fn arrange_alias_project_errors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::state::{dock::ToolWindowId, problems_window::Tab, project_problems::Status};

        self.sync_project_errors(cx);
        let (_, notice) = crate::aliases::project_alias_overlay(
            self.alias_project(),
            std::path::Path::new("tsconfig.json"),
        );
        self.code_quality.project.alias_notice = notice;
        self.code_quality.project.problems.status = Status::Done;
        self.problems_window.model.tab = Tab::Project;
        self.show_tool_window(ToolWindowId::Problems, window, cx);
    }
}
