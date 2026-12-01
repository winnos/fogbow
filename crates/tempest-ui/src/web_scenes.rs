use crate::{
    foundation::Foundation,
    state::{dock::ToolWindowId, settings_dialog::Page, web_scenes::WebScene},
    web_status::INSTALL_HINT,
};
use gpui::{Context, Window};
use std::path::PathBuf;
use tempest_lsp::{
    diagnostics::{Batch, Diagnostic},
    lifecycle::{Encoding, ServerId, State},
    sync::{Position, Range, key_to_uri},
    web::ServerKind,
};
use tempest_text::{EditCommand, EditKind};

const CSS_SCENE_SERVER: ServerId = ServerId(1);
const UNKNOWN_PROPERTY: &str = "tempest-invalid-property";

impl Foundation {
    pub fn prepare_web_scene_driver(&mut self) {
        self.lsp_shutdown_started = true;
        self.settings.eslint_enabled = false;
    }

    pub fn arrange_web_scene(
        &mut self,
        scene: WebScene,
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
            self.arrange_web_server_scene(scene, window, cx);
        }
    }

    pub fn web_scene_ready(&self, scene: WebScene) -> bool {
        self.web_document_ready(scene.file())
            && (self.lsp_shutdown_started || self.web_lsp_settled())
            && match scene {
                WebScene::CssDiagnostics => {
                    self.problems_window_showing()
                        && self.documents.active().is_some_and(|doc| {
                            doc.diagnostics.entries.iter().any(|entry| {
                                entry.server == CSS_SCENE_SERVER
                                    && entry.message.contains(UNKNOWN_PROPERTY)
                            })
                        })
                }
                WebScene::CssStatusReady => {
                    matches!(
                        self.web_server_state(ServerKind::Css),
                        Some(State::Ready { .. })
                    ) && self.web_language_server_menu_visible()
                }
                WebScene::StatusNotInstalled => {
                    matches!(self.web_server_state(ServerKind::Css), Some(State::NotFound(reason))
                        if reason.contains(INSTALL_HINT))
                        && self.web_language_server_menu_visible()
                }
                WebScene::SettingsLanguages => self
                    .settings_dialog
                    .as_ref()
                    .is_some_and(|dialog| dialog.page == Page::WebLanguages),
                _ => true,
            }
    }

    pub(crate) fn web_document_ready(&self, file: &str) -> bool {
        self.documents.active().is_some_and(|doc| {
            self.web_document_path(file)
                .is_some_and(|path| doc.matches_file_path(&path))
                && doc.buffer.is_some()
                && self.active_syntax_ready()
                && !doc.syntax.spans.is_empty()
        })
    }

    pub(crate) fn web_document_path(&self, file: &str) -> Option<PathBuf> {
        self.canonical_file_operation_root
            .as_ref()
            .map(|root| root.join(file))
    }
}

impl Foundation {
    fn arrange_web_server_scene(
        &mut self,
        scene: WebScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ready = || State::Ready {
            encoding: Encoding::Utf8,
            generation: 1,
        };
        match scene {
            WebScene::CssDiagnostics if self.web_lsp.scene_status.is_none() => {
                self.seed_css_scene_diagnostic(cx);
                self.web_lsp.scene_status = Some((ServerKind::Css, ready()));
                if !self.problems_window_showing() {
                    self.toggle_tool_window(ToolWindowId::Problems, window, cx);
                }
                self.sync_problems_window();
                self.hold_scene_caret(cx);
            }
            WebScene::CssStatusReady | WebScene::StatusNotInstalled
                if !self.web_language_server_menu_visible() =>
            {
                if self.web_lsp.scene_status.is_none() {
                    let state = if scene == WebScene::CssStatusReady {
                        ready()
                    } else {
                        State::NotFound(format!(
                            "CSS language server is not installed. Run `{INSTALL_HINT}`"
                        ))
                    };
                    self.web_lsp.scene_status = Some((ServerKind::Css, state));
                    cx.notify();
                    return;
                }
                self.toggle_web_language_server_menu(cx);
                if let Some(menu) = &mut self.menu {
                    menu.animate = false;
                }
            }
            WebScene::SettingsLanguages if self.settings_dialog.is_none() => {
                self.web_lsp.scene_status = Some((ServerKind::Css, ready()));
                self.open_settings_dialog(Page::WebLanguages, window, cx);
                self.hold_scene_caret(cx);
            }
            _ => {}
        }
    }

    fn seed_css_scene_diagnostic(&mut self, cx: &mut Context<Self>) {
        let doc = self.documents.active().unwrap();
        let original = doc.buffer.as_ref().unwrap();
        let end = original.len_bytes();
        let line = original.byte_to_utf8_position(end).row + 1;
        self.select_at(end, false, false, cx);
        self.edit(
            EditCommand::Insert("\n.card { tempest-invalid-property: 1; }\n"),
            EditKind::Isolated,
            cx,
        );
        self.select_at(0, false, false, cx);
        let doc = self.documents.active().unwrap();
        let key = doc.key().unwrap().clone();
        let uri = key_to_uri(&key).unwrap();
        self.receive_diagnostics(
            key,
            Batch {
                server: CSS_SCENE_SERVER,
                uri,
                version: None,
                diagnostics: vec![Diagnostic {
                    range: Range {
                        start: Position { line, character: 8 },
                        end: Position {
                            line,
                            character: 8 + UNKNOWN_PROPERTY.len(),
                        },
                    },
                    severity: Some(2),
                    code: Some("unknownProperties".into()),
                    source: Some("css".into()),
                    message: format!("Unknown property: '{UNKNOWN_PROPERTY}'"),
                    tags: Vec::new(),
                    data: None,
                }],
            },
            doc.version,
            doc.buffer.as_ref().unwrap().snapshot(),
            Encoding::Utf8,
        );
    }
}
