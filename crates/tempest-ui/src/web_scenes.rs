use crate::{
    foundation::Foundation,
    intentions::{IntentionsPopup, stylelint_actions},
    state::{
        dock::ToolWindowId, settings_dialog::Page, stylelint, tailwind_unknown,
        web_scenes::WebScene,
    },
    theme_adapter::ThemeAdapter,
    web_status::INSTALL_HINT,
};
use gpui::{Context, Window};
use std::path::PathBuf;
use tempest_format::{StylelintDiagnostic, StylelintFix, StylelintPosition, StylelintSeverity};
use tempest_lsp::{
    diagnostics::{Batch, Diagnostic},
    lifecycle::{Encoding, ServerId, State},
    sync::{Position, Range, key_to_uri},
    web::ServerKind,
};
use tempest_text::{EditCommand, EditKind};

const CSS_SCENE_SERVER: ServerId = ServerId(1);
const UNKNOWN_PROPERTY: &str = "tempest-invalid-property";
const TAILWIND_SCENE_SERVER: ServerId = ServerId(2);
const CONFLICTING_UTILITY: &str = "p-2";
const HEX_RULE: &str = "color-hex-length";

impl Foundation {
    pub fn prepare_web_scene_driver(&mut self) {
        self.lsp_shutdown_started = true;
        self.web_lsp.seeded_features = true;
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
            self.arrange_web_color_picker(scene, window, cx);
            self.arrange_web_html_tags(scene, window, cx);
            self.arrange_web_emmet(scene, window, cx);
        }
    }

    pub fn web_scene_ready(&self, scene: WebScene) -> bool {
        self.web_document_ready(scene.file())
            && self.swatches_settled()
            && self.stylelint_settled()
            && (if self.web_lsp.seeded_features {
                self.completion_requests_settled() && self.hover_request.is_none()
            } else {
                self.web_lsp_settled()
            })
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
                WebScene::SettingsLanguages => {
                    let scroll = &self.web_lsp.settings_scroll;
                    self.settings_dialog
                        .as_ref()
                        .is_some_and(|dialog| dialog.page == Page::WebLanguages)
                        && f32::from(scroll.bounds().size.height) > 0.
                        && scroll.offset().y == -scroll.max_offset().y
                }
                WebScene::CssStructure | WebScene::HtmlStructure => {
                    self.structure_presentation_ready()
                        && self.structure.model.visible().selected().is_some()
                }
                WebScene::CssDefinitionChooser => self.web_definition_chooser_ready(),
                WebScene::CssCompletion => self.json_completion_ready("color", false),
                WebScene::HtmlCompletion => self.json_completion_ready("class", false),
                WebScene::CssHover => {
                    self.arrange_hover_scene_ready(false)
                        && self.diagnostic_card_bounds.get().width > 0.
                }
                WebScene::CssCompletionLive => self.json_completion_ready("display", false),
                WebScene::ColorSwatchesCss => self.web_swatch_scene_ready(10),
                WebScene::ColorSwatchesTs => self.web_swatch_scene_ready(3),
                WebScene::ColorPicker | WebScene::ColorPickerAlpha | WebScene::ColorPickerTelex => {
                    self.color_picker_painted() && self.web_picker_matches(scene)
                }
                WebScene::TailwindCompletion => self.json_completion_ready("bg-red-500", false),
                WebScene::TailwindHover => {
                    self.arrange_hover_scene_ready(false)
                        && self.diagnostic_card_bounds.get().width > 0.
                }
                WebScene::TailwindApplyDiagnostic => {
                    self.problems_window_showing()
                        && self.documents.active().is_some_and(|doc| {
                            doc.diagnostics
                                .entries
                                .iter()
                                .any(|entry| entry.server == TAILWIND_SCENE_SERVER)
                        })
                }
                WebScene::TailwindUnknownClass => {
                    self.diagnostic_hover
                        .visible()
                        .is_some_and(|target| target.diagnostic.server == tailwind_unknown::SERVER)
                        && self.diagnostic_card_bounds.get().width > 0.
                }
                WebScene::StylelintProblems | WebScene::StylelintLive => {
                    self.stylelint_scene_diagnostic() && self.problems_window_showing()
                }
                WebScene::StylelintActions => {
                    self.stylelint_scene_diagnostic()
                        && self
                            .intentions
                            .as_ref()
                            .is_some_and(|popup| popup.refactor_scene_ready())
                }
                WebScene::HtmlAutoClose | WebScene::HtmlTagRename => {
                    self.web_html_tags_ready(scene)
                }
                WebScene::EmmetHtmlBefore
                | WebScene::EmmetHtml
                | WebScene::EmmetJsxBefore
                | WebScene::EmmetJsx
                | WebScene::EmmetCss
                | WebScene::EmmetError => self.web_emmet_ready(scene),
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
    fn web_emmet_ready(&self, scene: WebScene) -> bool {
        let Some(doc) = self.documents.active() else {
            return false;
        };
        let Some(buffer) = &doc.buffer else {
            return false;
        };
        let text = buffer.to_string();
        let caret = doc.selections.selections[0].head;
        match scene {
            WebScene::EmmetHtmlBefore => text[..caret].ends_with("ul>li.item*3"),
            WebScene::EmmetJsxBefore => text[..caret].ends_with("div.foo"),
            WebScene::EmmetHtml => {
                text.matches("<li class=\"item\"></li>").count() == 3
                    && text[..caret].ends_with("<li class=\"item\">")
                    && doc
                        .snippet
                        .as_ref()
                        .is_some_and(|session| session.current == 0)
            }
            WebScene::EmmetJsx => {
                text[..caret].ends_with("<div className=\"foo\">")
                    && text[caret..].starts_with("</div>")
            }
            WebScene::EmmetCss => text[..caret].ends_with("margin: 10px;"),
            WebScene::EmmetError => self.dialog.as_ref().is_some_and(|dialog| {
                dialog.title == "Could not expand Emmet abbreviation"
                    && dialog.body.contains("unexpected character")
            }),
            _ => false,
        }
    }

    fn arrange_web_emmet(&mut self, scene: WebScene, window: &mut Window, cx: &mut Context<Self>) {
        use crate::state::actions::ActionId;

        let (anchor, insert) = match scene {
            WebScene::EmmetHtmlBefore | WebScene::EmmetHtml => ("</h1>", "\n      ul>li.item*3"),
            WebScene::EmmetJsxBefore | WebScene::EmmetJsx => ("Web sample", "div.foo"),
            WebScene::EmmetCss => ("outline-color: rebeccapurple;", "\n  m10"),
            WebScene::EmmetError => ("</h1>", "\n      div>>"),
            _ => return,
        };
        if self.web_emmet_ready(scene) {
            return;
        }
        let Some(buffer) = self.documents.active().and_then(|doc| doc.buffer.as_ref()) else {
            return;
        };
        let text = buffer.to_string();
        if text.contains(insert) {
            return;
        }
        let Some(at) = text.find(anchor) else { return };
        self.select_at(at + anchor.len(), false, false, cx);
        if matches!(scene, WebScene::EmmetJsxBefore | WebScene::EmmetJsx) {
            self.select_at(at, true, false, cx);
        }
        self.edit(EditCommand::Insert(insert), EditKind::Isolated, cx);
        match scene {
            WebScene::EmmetHtmlBefore | WebScene::EmmetJsxBefore => {}
            WebScene::EmmetError => self.expand_emmet_action(cx),
            _ => self.editor_command(ActionId::Indent, window, cx),
        }
        self.hold_scene_caret(cx);
    }
}

impl Foundation {
    fn web_picker_matches(&self, scene: WebScene) -> bool {
        self.color_picker.as_ref().is_some_and(|picker| {
            self.documents
                .active()
                .and_then(|doc| {
                    let buffer = doc.buffer.as_ref()?;
                    buffer.line(buffer.byte_to_line(picker.session.range.start))
                })
                .is_some_and(|line| {
                    scene
                        .picker_property()
                        .is_some_and(|property| line.to_string().trim_start().starts_with(property))
                })
                && picker.session.input.composition().is_some()
                    == (scene == WebScene::ColorPickerTelex)
        })
    }

    fn arrange_web_color_picker(
        &mut self,
        scene: WebScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::state::color_picker::Control;
        use gpui::EntityInputHandler;
        use tempest_text::Selection;

        let Some(property) = scene.picker_property() else {
            return;
        };
        if self.web_picker_matches(scene) || !self.swatches_settled() {
            return;
        }
        self.close_color_picker(true, window, cx);
        let range = self.documents.active().and_then(|doc| {
            let buffer = doc.buffer.as_ref()?;
            let viewport = doc.viewport.borrow();
            viewport
                .inlays
                .swatches(0..=usize::MAX)
                .iter()
                .find_map(|literal| {
                    let range = literal.range.clone();
                    let line = buffer.line(buffer.byte_to_line(range.start))?;
                    line.to_string()
                        .trim_start()
                        .starts_with(property)
                        .then_some(range)
                })
        });
        if let Some(range) = range
            && self.open_color_picker_for_swatch(range, window, cx)
        {
            let picker = self.color_picker.as_mut().unwrap();
            picker.session.control = Control::Literal;
            if scene == WebScene::ColorPickerTelex {
                picker.session.input.selections.selections[0] = Selection {
                    anchor: 0,
                    head: picker.session.range.len(),
                };
                self.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
            }
            self.hold_scene_caret(cx);
        }
    }
}

impl Foundation {
    fn web_swatch_scene_ready(&self, expected: usize) -> bool {
        self.documents.active().is_some_and(|doc| {
            doc.viewport.borrow().inlays.swatches(0..=usize::MAX).len() == expected
        })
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
            WebScene::SettingsLanguages => {
                let scroll = &self.web_lsp.settings_scroll;
                if scroll.offset().y != -scroll.max_offset().y {
                    scroll.scroll_to_bottom();
                    cx.notify();
                }
            }
            WebScene::CssStructure | WebScene::HtmlStructure
                if !self.dock.showing(ToolWindowId::Structure) =>
            {
                let doc = self.documents.active().unwrap();
                let text = doc.buffer.as_ref().unwrap().to_string();
                let anchor = if scene == WebScene::CssStructure {
                    "&:focus-visible"
                } else {
                    "<main"
                };
                if let Some(byte) = text.find(anchor) {
                    self.select_at(byte + 1, false, false, cx);
                }
                self.toggle_tool_window(ToolWindowId::Structure, window, cx);
                self.hold_scene_caret(cx);
            }
            WebScene::CssDefinitionChooser
                if self.popup.is_none() && !self.definition_pending() =>
            {
                let source = self
                    .documents
                    .active()
                    .unwrap()
                    .buffer
                    .as_ref()
                    .unwrap()
                    .to_string();
                if let Some(card) = source.find(".card") {
                    self.select_at(card + 1, false, false, cx);
                    self.go_to_definition(cx);
                    self.hold_scene_caret(cx);
                }
            }
            WebScene::CssDefinitionChooser if self.web_definition_chooser_ready() => {
                self.hold_scene_caret(cx);
            }
            WebScene::CssCompletion | WebScene::HtmlCompletion | WebScene::CssCompletionLive => {
                self.arrange_web_completion_scene(scene, window, cx);
            }
            WebScene::CssHover if !self.diagnostic_hover.shown() => {
                self.arrange_web_hover_scene(cx);
            }
            WebScene::TailwindCompletion => self.arrange_tailwind_completion_scene(window, cx),
            WebScene::TailwindHover if !self.diagnostic_hover.shown() => {
                self.arrange_tailwind_hover_scene(cx);
            }
            WebScene::TailwindApplyDiagnostic if self.web_lsp.scene_status.is_none() => {
                self.web_lsp.scene_status = Some((ServerKind::Tailwind, ready()));
                self.seed_tailwind_apply_diagnostic(cx);
                if !self.problems_window_showing() {
                    self.toggle_tool_window(ToolWindowId::Problems, window, cx);
                }
                self.sync_problems_window();
                self.hold_scene_caret(cx);
            }
            WebScene::TailwindUnknownClass if !self.diagnostic_hover.shown() => {
                self.arrange_tailwind_unknown_class_scene(cx);
            }
            WebScene::StylelintProblems | WebScene::StylelintActions | WebScene::StylelintLive => {
                self.arrange_stylelint_scene(scene, window, cx);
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

impl Foundation {
    fn arrange_tailwind_unknown_class_scene(&mut self, cx: &mut Context<Self>) {
        use crate::state::{diagnostics::Target, hover::WordKey};

        let doc = self
            .documents
            .get_mut(self.documents.active.unwrap())
            .unwrap();
        let source = doc.buffer.as_ref().unwrap().to_string();
        let token = "bg-gren-500";
        let Some(byte) = source.find(token) else {
            return;
        };
        let row = tailwind_unknown::diagnostic(token, byte..byte + token.len());
        doc.diagnostics.receive_local(
            tailwind_unknown::SERVER,
            vec![row.clone()],
            doc.version,
            doc.version,
        );
        self.select_at(byte + 1, false, false, cx);
        let doc = self.documents.active().unwrap();
        self.diagnostic_hover.show_at_caret(
            Some(Target {
                document: doc.id,
                version: doc.version,
                diagnostic: row,
                related: Vec::new(),
                bounds: Default::default(),
            }),
            Some(WordKey {
                document: doc.id,
                version: doc.version,
                range: byte..byte + token.len(),
                selections: doc.selections.clone(),
            }),
            self.input.epoch.elapsed().as_millis() as u64,
        );
        self.hold_scene_caret(cx);
        cx.notify();
    }

    fn arrange_tailwind_completion_scene(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::web_completion::{scene_answer, tailwind_scene_answer};
        let doc = self.documents.active().unwrap();
        if doc.completion.showing.is_some() || doc.completion.requesting.is_some() {
            return;
        }
        let Some(start) = doc
            .buffer
            .as_ref()
            .unwrap()
            .to_string()
            .find("bg-red-500/50")
        else {
            return;
        };
        self.focus_editor(window, cx);
        self.select_at(start, false, false, cx);
        self.select_at(start + "bg-red-500/50".len(), true, false, cx);
        self.edit(EditCommand::Insert("bg-"), EditKind::Isolated, cx);
        self.hold_scene_caret(cx);
        let version = self.documents.active().unwrap().version;
        self.seed_tailwind_completion(
            tailwind_scene_answer(
                version,
                [
                    ("bg-red-500", [251, 44, 54]),
                    ("bg-orange-500", [255, 105, 0]),
                    ("bg-sky-500", [0, 166, 244]),
                    ("bg-emerald-500", [0, 188, 125]),
                ]
                .map(|(label, color)| (label.to_owned(), color)),
            ),
            Some(scene_answer(version, &["bg-color"], 10)),
            start + "bg-".len(),
            cx,
        );
    }

    fn arrange_tailwind_hover_scene(&mut self, cx: &mut Context<Self>) {
        use crate::state::{hover::WordKey, lsp::HoverAnswer};
        use tempest_lsp::hover::{Markup, MarkupKind};
        let doc = self.documents.active().unwrap();
        let Some(byte) = doc
            .buffer
            .as_ref()
            .unwrap()
            .to_string()
            .find("bg-red-500/50")
            .map(|byte| byte + 3)
        else {
            return;
        };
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
                    kind: MarkupKind::Code("css".into()),
                    text: ".bg-red-500\\/50 {\n  background-color: color-mix(in oklab, var(--color-red-500) 50%, transparent);\n}".into(),
                }],
                range: None,
            })
        }, cx);
        self.hold_scene_caret(cx);
    }

    fn seed_tailwind_apply_diagnostic(&mut self, cx: &mut Context<Self>) {
        let buffer = self.documents.active().unwrap().buffer.as_ref().unwrap();
        let end = buffer.len_bytes();
        let line = buffer.byte_to_utf8_position(end).row + 1;
        self.select_at(end, false, false, cx);
        self.edit(
            EditCommand::Insert("\n.card { @apply p-2 p-4; }\n"),
            EditKind::Isolated,
            cx,
        );
        self.select_at(0, false, false, cx);
        let doc = self.documents.active().unwrap();
        let key = doc.key().unwrap().clone();
        self.receive_diagnostics(
            key.clone(),
            Batch {
                server: TAILWIND_SCENE_SERVER,
                uri: key_to_uri(&key).unwrap(),
                version: None,
                diagnostics: vec![Diagnostic {
                    range: Range {
                        start: Position {
                            line,
                            character: 15,
                        },
                        end: Position {
                            line,
                            character: 15 + CONFLICTING_UTILITY.len(),
                        },
                    },
                    severity: Some(2),
                    code: Some("cssConflict".into()),
                    source: Some("tailwindcss".into()),
                    message: "'p-2' applies the same CSS properties as 'p-4'.".into(),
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

impl Foundation {
    fn web_definition_chooser_ready(&self) -> bool {
        !self.definition_pending()
            && self
                .popup
                .as_ref()
                .and_then(|popup| popup.symbols.as_ref())
                .is_some_and(|symbols| {
                    symbols.kind == crate::state::symbols::SymbolList::Targets
                        && symbols.rows.len() == 2
                })
    }
}

impl Foundation {
    fn arrange_web_completion_scene(
        &mut self,
        scene: WebScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let live = scene == WebScene::CssCompletionLive;
        let doc = self.documents.active().unwrap();
        if doc.completion.showing.is_some()
            || doc.completion.requesting.is_some()
            || (live && !self.web_lsp_settled())
        {
            return;
        }
        let (target, prefix, labels, kind): (_, _, &[_], _) = match scene {
            WebScene::HtmlCompletion => (
                "class=\"card\"",
                "",
                &["class", "id", "role", "tabindex", "title"],
                10,
            ),
            WebScene::CssCompletion => (
                "color: var(--accent);",
                "col",
                &[
                    "color",
                    "color-scheme",
                    "column-count",
                    "column-gap",
                    "column-width",
                ],
                10,
            ),
            _ => ("color: var(--accent);", "disp", &[], 10),
        };
        let source = doc.buffer.as_ref().unwrap().to_string();
        if let Some(start) = source.find(target) {
            self.focus_editor(window, cx);
            self.select_at(start, false, false, cx);
            self.select_at(start + target.len(), true, false, cx);
            self.edit(EditCommand::Insert(prefix), EditKind::Isolated, cx);
            self.hold_scene_caret(cx);
            if !live {
                let version = self.documents.active().unwrap().version;
                self.seed_web_completion(
                    crate::web_completion::scene_answer(version, labels, kind),
                    start,
                    cx,
                );
            }
        } else if live {
            self.trigger_completion(cx);
            self.hold_scene_caret(cx);
        }
    }

    fn arrange_web_hover_scene(&mut self, cx: &mut Context<Self>) {
        use crate::state::{hover::WordKey, lsp::HoverAnswer};
        use tempest_lsp::hover::{Markup, MarkupKind};

        let doc = self.documents.active().unwrap();
        let source = doc.buffer.as_ref().unwrap().to_string();
        let Some(byte) = source.find("color: var(--accent)") else {
            return;
        };
        self.select_at(byte + 1, false, false, cx);
        let doc = self.documents.active().unwrap();
        let key = WordKey {
            document: doc.id,
            version: doc.version,
            range: byte + 1..byte + 1,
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
                    text: "**color**\n\nSets the foreground color of an element’s text and text decorations.\n\n```css\ncolor: rebeccapurple;\n```".into(),
                }],
                range: None,
            })
        }, cx);
        self.hold_scene_caret(cx);
    }
}

impl Foundation {
    fn stylelint_scene_diagnostic(&self) -> bool {
        self.documents.active().is_some_and(|doc| {
            doc.diagnostics.entries.iter().any(|entry| {
                entry.server == stylelint::SERVER && entry.code.as_deref() == Some(HEX_RULE)
            })
        })
    }

    fn arrange_stylelint_scene(
        &mut self,
        scene: WebScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.stylelint_scene_diagnostic() && scene != WebScene::StylelintLive {
            self.seed_stylelint_scene(scene, cx);
        }
        if scene != WebScene::StylelintActions
            && self.stylelint_scene_diagnostic()
            && !self.problems_window_showing()
        {
            self.toggle_tool_window(ToolWindowId::Problems, window, cx);
            self.sync_problems_window();
            self.hold_scene_caret(cx);
        }
    }

    fn seed_stylelint_scene(&mut self, scene: WebScene, cx: &mut Context<Self>) {
        let doc = self.documents.active().unwrap();
        let buffer = doc.server_snapshot().unwrap();
        let Some(hex) = buffer.to_string().find(concat!("#", "6699ff")) else {
            return;
        };
        let position = |byte| {
            let point = buffer.byte_to_utf16_position(byte);
            StylelintPosition {
                line: point.row,
                column: point.column,
            }
        };
        let warning = StylelintDiagnostic {
            start: position(hex),
            end: position(hex + 7),
            severity: StylelintSeverity::Warning,
            message: format!("Expected a shorter hex color ({HEX_RULE})"),
            rule: Some(HEX_RULE.into()),
            fix: Some(StylelintFix {
                text: "9".into(),
                range: [
                    buffer.byte_to_utf16_offset(hex + 2),
                    buffer.byte_to_utf16_offset(hex + 6),
                ],
            }),
        };
        let actions = (scene == WebScene::StylelintActions)
            .then(|| stylelint_actions::actions_at(&buffer, hex, std::slice::from_ref(&warning)));
        let key = doc.key().unwrap().clone();
        let uri = key_to_uri(&key).unwrap();
        let id = doc.id;
        self.receive_diagnostics(
            key,
            Batch {
                server: stylelint::SERVER,
                uri,
                version: None,
                diagnostics: vec![crate::stylelint::lsp_diagnostic(warning)],
            },
            doc.version,
            buffer,
            Encoding::Utf16,
        );
        if let Some(actions) = actions {
            self.select_at(hex, false, false, cx);
            let mut popup = IntentionsPopup::new(
                id,
                hex,
                cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize,
            );
            popup.list.replace_stylelint(actions, "");
            self.intentions = Some(popup);
            self.hold_scene_caret(cx);
            cx.notify();
        }
    }
}

impl Foundation {
    fn web_html_tags_ready(&self, scene: WebScene) -> bool {
        self.documents.active().is_some_and(|doc| {
            let Some(buffer) = &doc.buffer else {
                return false;
            };
            let caret = doc.selections.selections[0].head;
            let text = buffer.to_string();
            match scene {
                WebScene::HtmlAutoClose => text
                    .find("<section></section>")
                    .is_some_and(|start| caret == start + "<section>".len()),
                WebScene::HtmlTagRename => {
                    doc.tag_mirror().is_some()
                        && text.contains("<menu><li>CSS, SCSS and Less</li></menu>")
                }
                _ => false,
            }
        })
    }

    fn arrange_web_html_tags(
        &mut self,
        scene: WebScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use gpui::EntityInputHandler;

        if !matches!(scene, WebScene::HtmlAutoClose | WebScene::HtmlTagRename)
            || self.web_html_tags_ready(scene)
        {
            return;
        }
        let Some(doc) = self.documents.active() else {
            return;
        };
        let Some(buffer) = &doc.buffer else { return };
        let text = buffer.to_string();
        match scene {
            WebScene::HtmlAutoClose => {
                let Some(heading) = text.find("</h1>") else {
                    return;
                };
                self.select_at(heading + "</h1>".len(), false, false, cx);
                self.edit(
                    EditCommand::Insert("\n      <section"),
                    EditKind::Isolated,
                    cx,
                );
                self.replace_text_in_range(None, ">", window, cx);
            }
            WebScene::HtmlTagRename => {
                let Some(open) = text.find("<ul><li>") else {
                    return;
                };
                self.select_at(open + 1, false, false, cx);
                self.select_at(open + "<ul".len(), true, false, cx);
                self.replace_text_in_range(None, "menu", window, cx);
            }
            _ => return,
        }
        self.hold_scene_caret(cx);
    }
}
