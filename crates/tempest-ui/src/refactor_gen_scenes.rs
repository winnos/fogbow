use gpui::{Context, Window};

use crate::{
    foundation::Foundation,
    owned_popup::Owned,
    state::{refactor_gen_scenes::RefactorGenScene, refactor_scenes::RefactorScene},
};

impl Foundation {
    pub fn prepare_refactor_gen_scene_driver(
        &mut self,
        scene: Option<RefactorGenScene>,
        _: &mut Context<Self>,
    ) {
        if scene.is_some() {
            self.lsp_shutdown_started = true;
            self.settings.eslint_enabled = false;
            self.settings.project_errors = false;
        }
    }

    pub fn arrange_refactor_gen_scene(
        &mut self,
        scene: RefactorGenScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.refactor_gen_scene_path(scene) else {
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
        if self.document_scene_ready || !self.documents_ready() || !self.active_syntax_ready() {
            return;
        }
        if matches!(
            scene,
            RefactorGenScene::PostfixPopup
                | RefactorGenScene::PostfixChooser
                | RefactorGenScene::SettingsPostfix
        ) {
            self.arrange_postfix_scene(scene, window, cx);
            return;
        }
        if matches!(
            scene,
            RefactorGenScene::GeneratePopup
                | RefactorGenScene::GenerateChecklist
                | RefactorGenScene::GenerateEmpty
        ) {
            let start = if scene == RefactorGenScene::GenerateEmpty {
                0
            } else {
                self.documents
                    .active()
                    .unwrap()
                    .buffer
                    .as_ref()
                    .unwrap()
                    .to_string()
                    .find("balance")
                    .expect("account scene field")
            };
            self.focus_editor(window, cx);
            self.select_at(start, false, false, cx);
            self.open_generate(window, cx);
            if scene == RefactorGenScene::GenerateChecklist {
                self.accept_generate(0, window, cx);
            }
            self.document_scene_ready = true;
            self.hold_scene_caret(cx);
            return;
        }
        if matches!(
            scene,
            RefactorGenScene::IntroduceFieldOptions | RefactorGenScene::IntroduceFieldRename
        ) {
            self.focus_editor(window, cx);
            if scene == RefactorGenScene::IntroduceFieldOptions {
                let expression = "Math.round(this.price * 1.1)";
                let start = self
                    .documents
                    .active()
                    .unwrap()
                    .buffer
                    .as_ref()
                    .unwrap()
                    .to_string()
                    .find(expression)
                    .expect("field initializer scene expression");
                self.select_at(start, false, false, cx);
                self.select_at(start + expression.len(), true, false, cx);
                self.open_introduce_field(window, cx);
            } else {
                self.seed_symbol_rename_scene(
                    RefactorScene::RenameInPlace,
                    "roundedPrice",
                    window,
                    cx,
                );
            }
            self.document_scene_ready = true;
            self.hold_scene_caret(cx);
            return;
        }
        if matches!(
            scene,
            RefactorGenScene::ChangeSignatureDialog
                | RefactorGenScene::ChangeSignatureTelex
                | RefactorGenScene::ChangeSignaturePreview
        ) {
            self.arrange_change_signature_scene(scene, window, cx);
            return;
        }
        if matches!(
            scene,
            RefactorGenScene::SafeDeleteSymbol | RefactorGenScene::SafeDeleteFile
        ) {
            self.arrange_safe_delete_scene(scene == RefactorGenScene::SafeDeleteFile, window, cx);
            return;
        }
        if scene.react_source().is_some() {
            self.arrange_react_scene(scene, window, cx);
            return;
        }
        let selected = match scene {
            RefactorGenScene::SurroundPopupTs => "console.log(\"Reading:\", celsius)",
            RefactorGenScene::SurroundPopupTsx | RefactorGenScene::SurroundJsxLinked => {
                "<section>Local forecast</section>"
            }
            RefactorGenScene::PostfixPopup
            | RefactorGenScene::PostfixChooser
            | RefactorGenScene::SettingsPostfix => unreachable!(),
            RefactorGenScene::GeneratePopup
            | RefactorGenScene::GenerateChecklist
            | RefactorGenScene::GenerateEmpty => unreachable!(),
            RefactorGenScene::IntroduceFieldOptions | RefactorGenScene::IntroduceFieldRename => {
                unreachable!()
            }
            RefactorGenScene::ChangeSignatureDialog
            | RefactorGenScene::ChangeSignatureTelex
            | RefactorGenScene::ChangeSignaturePreview => unreachable!(),
            RefactorGenScene::SafeDeleteSymbol | RefactorGenScene::SafeDeleteFile => unreachable!(),
            RefactorGenScene::ExtractComponentDialog
            | RefactorGenScene::ExtractComponentTelex
            | RefactorGenScene::ReactConvertPreview
            | RefactorGenScene::ReactConvertRefused => unreachable!(),
        };
        let buffer = self.documents.active().unwrap().buffer.as_ref().unwrap();
        let start = buffer
            .to_string()
            .find(selected)
            .expect("scene fixture selection");
        self.focus_editor(window, cx);
        self.select_at(start, false, false, cx);
        self.select_at(start + selected.len(), true, false, cx);
        self.open_surround_with(window, cx);
        if scene == RefactorGenScene::SurroundJsxLinked {
            self.accept_surround_with(9, window, cx);
        }
        self.document_scene_ready = true;
        self.hold_scene_caret(cx);
    }

    pub fn refactor_gen_scene_ready(&self, scene: RefactorGenScene) -> bool {
        self.document_scene_ready
            && self.syntax_errors_settled()
            && self.inlay_hints_settled()
            && match scene {
                RefactorGenScene::SurroundPopupTs | RefactorGenScene::SurroundPopupTsx => {
                    self.owned_popup() == Some(&Owned::SurroundWith)
                        && self.refactor_gen.list_bounds.get().width > 0.
                }
                RefactorGenScene::SurroundJsxLinked => self.documents.active().is_some_and(|doc| {
                    doc.snippet.as_ref().is_some_and(|snippet| {
                        snippet.stops[0].len() == 2 && snippet.mirror_complete(&doc.selections)
                    })
                }),
                RefactorGenScene::PostfixPopup => {
                    self.postfix_scene_list_visible() && self.completion_ui.bounds.get().width > 0.
                }
                RefactorGenScene::PostfixChooser => {
                    self.owned_popup() == Some(&Owned::PostfixExpression)
                        && self.refactor_gen.list_bounds.get().width > 0.
                }
                RefactorGenScene::SettingsPostfix => {
                    self.settings_dialog.as_ref().is_some_and(|dialog| {
                        dialog.page == crate::state::settings_dialog::Page::PostfixTemplates
                    })
                }
                RefactorGenScene::GeneratePopup | RefactorGenScene::GenerateEmpty => {
                    self.owned_popup() == Some(&Owned::Generate)
                        && self.refactor_gen.list_bounds.get().width > 0.
                }
                RefactorGenScene::GenerateChecklist => {
                    self.owned_popup() == Some(&Owned::GenerateMembers)
                        && self.refactor_gen.list_bounds.get().width > 0.
                }
                RefactorGenScene::IntroduceFieldOptions => {
                    self.owned_popup() == Some(&Owned::IntroduceField)
                        && self.refactor_gen.list_bounds.get().width > 0.
                }
                RefactorGenScene::IntroduceFieldRename => {
                    self.symbol_rename_scene_ready(RefactorScene::RenameInPlace)
                }
                RefactorGenScene::ChangeSignatureDialog
                | RefactorGenScene::ChangeSignatureTelex => {
                    self.owned_popup() == Some(&Owned::ChangeSignature)
                        && self.input.line_bounds.is_some()
                        && (scene != RefactorGenScene::ChangeSignatureTelex
                            || self.input_composition().is_some())
                }
                RefactorGenScene::ChangeSignaturePreview => {
                    self.refactor.preview.is_some()
                        && self
                            .dock
                            .showing(crate::state::dock::ToolWindowId::RefactorPreview)
                }
                RefactorGenScene::SafeDeleteSymbol | RefactorGenScene::SafeDeleteFile => {
                    self.dialog.as_ref().is_some_and(|dialog| {
                        matches!(dialog.kind, crate::state::dialog::Kind::SafeDelete { .. })
                    })
                }
                RefactorGenScene::ExtractComponentDialog
                | RefactorGenScene::ExtractComponentTelex => {
                    self.owned_popup() == Some(&Owned::ExtractComponent)
                        && self.input.line_bounds.is_some()
                        && (scene != RefactorGenScene::ExtractComponentTelex
                            || self.input_composition().is_some())
                }
                RefactorGenScene::ReactConvertPreview => {
                    self.refactor
                        .preview
                        .as_ref()
                        .is_some_and(|preview| preview.can_apply())
                        && self
                            .dock
                            .showing(crate::state::dock::ToolWindowId::RefactorPreview)
                }
                RefactorGenScene::ReactConvertRefused => {
                    self.dialog.as_ref().is_some_and(|dialog| {
                        dialog.title == crate::state::react_refactor::Conversion::ToFunction.title()
                            && dialog.body.contains("lifecycle method componentDidUpdate")
                    })
                }
            }
    }

    fn refactor_gen_scene_path(&self, scene: RefactorGenScene) -> Option<std::path::PathBuf> {
        if let Some(source) = scene.react_source() {
            return Some(self.canonical_file_operation_root.as_ref()?.join(source));
        }
        let name = match scene {
            RefactorGenScene::SurroundPopupTs => "surround.ts",
            RefactorGenScene::SurroundPopupTsx | RefactorGenScene::SurroundJsxLinked => {
                "surround-view.tsx"
            }
            RefactorGenScene::PostfixPopup
            | RefactorGenScene::PostfixChooser
            | RefactorGenScene::SettingsPostfix => "postfix.ts",
            RefactorGenScene::GeneratePopup | RefactorGenScene::GenerateChecklist => "account.ts",
            RefactorGenScene::GenerateEmpty => "account.test.ts",
            RefactorGenScene::IntroduceFieldOptions | RefactorGenScene::IntroduceFieldRename => {
                "introduce-field.ts"
            }
            RefactorGenScene::ChangeSignatureDialog
            | RefactorGenScene::ChangeSignatureTelex
            | RefactorGenScene::ChangeSignaturePreview => "pricing.ts",
            RefactorGenScene::SafeDeleteSymbol | RefactorGenScene::SafeDeleteFile => {
                "legacy-report.ts"
            }
            RefactorGenScene::ExtractComponentDialog
            | RefactorGenScene::ExtractComponentTelex
            | RefactorGenScene::ReactConvertPreview
            | RefactorGenScene::ReactConvertRefused => unreachable!(),
        };
        Some(
            self.canonical_file_operation_root
                .as_ref()?
                .join("src/refactor-gen")
                .join(name),
        )
    }

    fn arrange_react_scene(
        &mut self,
        scene: RefactorGenScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::state::react_refactor::Conversion;

        let source = self
            .documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .serialize();
        let selected = match scene {
            RefactorGenScene::ExtractComponentDialog | RefactorGenScene::ExtractComponentTelex => {
                "<section onClick={showScore}><Badge label={initials} /><span>{props.score}</span></section>"
            }
            RefactorGenScene::ReactConvertPreview => "Counter",
            RefactorGenScene::ReactConvertRefused => "LegacyTimer",
            _ => unreachable!(),
        };
        let byte = source.find(selected).expect("React scene caret");
        self.focus_editor(window, cx);
        self.select_at(byte, false, false, cx);
        if matches!(
            scene,
            RefactorGenScene::ExtractComponentDialog | RefactorGenScene::ExtractComponentTelex
        ) {
            self.select_at(byte + selected.len(), true, false, cx);
            self.seed_extract_component_scene(
                scene == RefactorGenScene::ExtractComponentTelex,
                window,
                cx,
            );
        } else {
            self.convert_react_component(Conversion::ToFunction, window, cx);
        }
        self.document_scene_ready = true;
        self.hold_scene_caret(cx);
    }

    fn arrange_postfix_scene(
        &mut self,
        scene: RefactorGenScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::state::{
            completion::{self, List},
            lsp::{Additional, CompletionAnswer, ItemAnswer, ItemPayload, ItemRanges, MainEdit},
            settings_dialog::Page,
        };
        use std::sync::Arc;

        self.focus_editor(window, cx);
        if scene == RefactorGenScene::SettingsPostfix {
            self.open_settings_dialog(Page::PostfixTemplates, window, cx);
        } else {
            let chooser = scene == RefactorGenScene::PostfixChooser;
            let expression = if chooser {
                "forecast.today.not"
            } else {
                "servings.for"
            };
            let doc = self.documents.active().unwrap();
            let source = doc.buffer.as_ref().unwrap().to_string();
            let caret =
                source.find(expression).expect("postfix fixture expression") + expression.len();
            self.select_at(caret, false, false, cx);
            let mut current = self.signature_current().unwrap();
            current.generation = Some(0);
            let doc = self.documents.get_mut(current.document.unwrap()).unwrap();
            let buffer = doc.buffer.as_ref().unwrap();
            let word = completion::word_start(buffer, caret).unwrap();
            let request = doc.completion.begin(&current, word, caret, true);
            let input = crate::postfix::Input::capture(doc, &request).unwrap();
            let id = doc.completion.next_list_id();
            let version = doc.version;
            let mut items = Vec::new();
            if !chooser {
                items.push(ItemAnswer {
                    payload: ItemPayload {
                        label: "forEach".into(),
                        label_detail: None,
                        label_description: None,
                        kind: 2,
                        detail: Some("Iterate over array items".into()),
                        documentation: None,
                        deprecated: false,
                        preselect: false,
                        sort_text: None,
                        filter_text: "forEach".into(),
                        insert: "forEach".into(),
                        snippet: false,
                        edit_text: None,
                        raw: Arc::new(serde_json::Value::Null),
                    },
                    ranges: ItemRanges {
                        version,
                        main: MainEdit::Default { invalid: false },
                        additional: Additional::Valid(Vec::new()),
                    },
                });
            }
            let server = List::prepare(
                id,
                &request,
                CompletionAnswer {
                    version,
                    items,
                    incomplete: false,
                    truncated: false,
                },
            );
            let list = input
                .merge(doc.syntax.tree(version).cloned(), server, &request, "")
                .unwrap();
            assert!(doc.completion.adopt(list, &current, buffer, caret, false));
            let list = doc.completion.showing.as_mut().unwrap();
            list.apply_ranked(list.rank(|| false).unwrap());
            self.refactor_gen.postfix_scene_list = Some((doc.id, id));
            if chooser {
                self.accept_completion(window, cx);
            }
        }
        self.document_scene_ready = true;
        self.hold_scene_caret(cx);
    }

    pub(crate) fn postfix_scene_list_visible(&self) -> bool {
        self.refactor_gen
            .postfix_scene_list
            .is_some_and(|(document, id)| {
                self.documents.active().is_some_and(|doc| {
                    doc.id == document
                        && doc
                            .completion
                            .showing
                            .as_ref()
                            .is_some_and(|list| list.id == id)
                })
            })
    }
}

impl Foundation {
    fn arrange_change_signature_scene(
        &mut self,
        scene: RefactorGenScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::{
            refactor::Origin,
            state::{
                change_signature::{self, Cell, Column, Form, Param, Rewrite},
                lsp::UsageTarget,
            },
        };
        use gpui::EntityInputHandler;
        use tempest_lsp::{lifecycle::Encoding, sync::Range};
        use tempest_project::DocumentKey;
        use tempest_syntax::call_sites::signature_at;
        use tempest_text::Buffer;

        let doc = self.documents.active().unwrap();
        let version = doc.version;
        let path = doc.key().unwrap().path().to_owned();
        let before = doc.buffer.as_ref().unwrap().snapshot();
        let byte = before.serialize().find("function total").unwrap() + "function ".len();
        let signature = signature_at(doc.syntax.tree(version).unwrap(), &before, byte).unwrap();
        let mut form = Form::from_signature(&signature, &before, true);
        self.focus_editor(window, cx);
        self.select_at(byte, false, false, cx);
        if scene == RefactorGenScene::ChangeSignaturePreview {
            let Some(root) = self.canonical_file_operation_root.clone() else {
                return;
            };
            let key = DocumentKey::new(root.join("src/refactor-gen/pricing-callers.ts")).unwrap();
            let callers =
                include_str!("../../../fixtures/ts-sample/src/refactor-gen/pricing-callers.ts");
            let source = Buffer::new(callers);
            let encoding = Encoding::Utf16;
            let targets = callers
                .match_indices("total")
                .map(|(byte, text)| UsageTarget {
                    key: key.clone(),
                    range: Range {
                        start: encoding.position(&source, byte),
                        end: encoding.position(&source, byte + text.len()),
                    },
                    encoding,
                })
                .collect();
            form.rows.swap(0, 1);
            form.rows.push(Param {
                name: "tax".into(),
                ty: "number".into(),
                call_value: "0".into(),
                ..Param::default()
            });
            let sources = self.refactor_sources();
            let worker = cx.background_executor().spawn(async move {
                change_signature::plan(
                    Rewrite {
                        path: &path,
                        version: Some(version),
                        before: &before,
                        signature: &signature,
                        form: &form,
                    },
                    targets,
                    Vec::new(),
                    &sources,
                    &root,
                )
                .expect("Change Signature preview fixture")
            });
            cx.spawn(async move |owner, cx| {
                let plan = worker.await;
                let _ = owner.update(cx, |view, cx| {
                    let mut origin = Origin::new("Change Signature");
                    origin.preview = true;
                    view.start_refactor(plan, origin, cx);
                });
            })
            .detach();
        } else {
            form.rows[0].default = "1".into();
            form.focus = Cell::Param(0, Column::Name);
            self.show_change_signature(None, form, window, cx);
            if scene == RefactorGenScene::ChangeSignatureTelex {
                self.replace_and_mark_text_in_range(None, "giá", None, window, cx);
            }
        }
        self.document_scene_ready = true;
        self.hold_scene_caret(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        refactor_test_support::Workbench,
        state::{
            scenes::{SCENES, Step},
            theme::Appearance,
        },
        theme_adapter::ThemeAdapter,
    };
    use gpui::TestAppContext;
    use std::{path::Path, time::Duration};

    #[gpui::test]
    fn each_built_scene_reaches_idle_in_both_themes(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ts-sample");
        let root = tempfile::tempdir().unwrap();
        for file in [
            "src/session/store.ts",
            "src/refactor-gen/surround.ts",
            "src/refactor-gen/surround-view.tsx",
            "src/refactor-gen/postfix.ts",
            "src/refactor-gen/account.ts",
            "src/refactor-gen/account.test.ts",
            "src/refactor-gen/introduce-field.ts",
            "src/refactor-gen/pricing.ts",
            "src/refactor-gen/pricing-callers.ts",
            "src/refactor-gen/legacy-report.ts",
            "src/refactor-gen/legacy-report-user.ts",
        ] {
            let path = root.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::copy(fixture.join(file), path).unwrap();
        }
        let react_fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/react-sample");
        let react_root = tempfile::tempdir().unwrap();
        for file in [
            "src/profile-card.tsx",
            "src/badge.jsx",
            "src/counter.tsx",
            "src/legacy-timer.tsx",
        ] {
            let path = react_root.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::copy(react_fixture.join(file), path).unwrap();
        }
        let mut count = 0;
        for scene in SCENES {
            let [Step::ShowShell, Step::MainTree, Step::RefactorGen(kind)] = *scene.steps else {
                continue;
            };
            count += 1;
            for appearance in [Appearance::Dark, Appearance::Light] {
                let project = if kind.react_source().is_some() {
                    react_root.path()
                } else {
                    root.path()
                };
                let mut work = Workbench::new(project, cx);
                let trust = tempfile::tempdir().unwrap();
                work.update(|view, _, cx| {
                    cx.set_global(ThemeAdapter::new(appearance));
                    view.prepare_refactor_gen_scene_driver(Some(kind), cx);
                    view.begin_folder_trust(trust.path().to_owned(), cx);
                    let tree = kind.react_source().map_or(
                        crate::tree::TreeScene::Main,
                        crate::tree::TreeScene::ReactSource,
                    );
                    view.arrange_tree(tree, cx);
                });
                work.settle();
                work.update(|view, _, cx| view.answer_folder_trust(true, cx));
                work.settle();
                assert!(work.read(|view, cx| view.tree_scene_ready(cx)));
                let debounce = work.read(|_, cx| {
                    cx.global::<ThemeAdapter>()
                        .scales
                        .motion
                        .syntax_error_delay_ms as u64
                });
                for _ in 0..4 {
                    work.update(|view, window, cx| {
                        if !view.refactor_gen_scene_ready(kind) {
                            view.arrange_refactor_gen_scene(kind, window, cx);
                        }
                    });
                    work.settle();
                    work.visual
                        .executor()
                        .advance_clock(Duration::from_millis(debounce));
                    work.visual
                        .update(|window, cx| window.simulate_next_frame(cx));
                    work.settle();
                }
                work.read(|view, _| {
                    assert!(
                        view.refactor_gen_scene_ready(kind),
                        "{} {appearance:?}: arranged={}, documents={}, syntax={}, hints={}, popup={:?}, bounds={:?}",
                        scene.name,
                        view.document_scene_ready,
                        view.documents_ready(),
                        view.syntax_errors_settled(),
                        view.inlay_hints_settled(),
                        view.owned_popup(),
                        view.refactor_gen.list_bounds.get(),
                    );
                    assert!(view.lsp_session.is_none(), "{}", scene.name);
                    match kind {
                        RefactorGenScene::GeneratePopup => {
                            let items = &view.popup.as_ref().unwrap().state.items;
                            assert_eq!(items.len(), 7);
                            assert!(items.iter().any(|item| item.enabled && item.text == "Test File…"));
                        }
                        RefactorGenScene::GenerateChecklist => {
                            let items = &view.popup.as_ref().unwrap().state.items;
                            assert_eq!(items.iter().map(|item| item.text.as_str()).collect::<Vec<_>>(), ["balance", "name"]);
                        }
                        RefactorGenScene::GenerateEmpty => {
                            let items = &view.popup.as_ref().unwrap().state.items;
                            assert_eq!(items.len(), 1);
                            assert_eq!(items[0].text, "Nothing to generate here");
                        }
                        RefactorGenScene::IntroduceFieldOptions => {
                            let items = &view.popup.as_ref().unwrap().state.items;
                            assert!(items.iter().any(|item| {
                                !item.enabled
                                    && item.text == "Constructor · Used in a field initializer"
                            }));
                        }
                        RefactorGenScene::IntroduceFieldRename => {
                            let doc = view.documents.active().unwrap();
                            assert_eq!(doc.selections.selections.len(), 3);
                            assert!(doc.selections.selections.iter().all(|selection| {
                                doc.buffer.as_ref().unwrap().slice(selection.range())
                                    .unwrap().to_string() == "roundedPrice"
                            }));
                        }
                        RefactorGenScene::ChangeSignatureDialog | RefactorGenScene::ChangeSignatureTelex => {
                            let form = &view.refactor_gen.signature.as_ref().unwrap().form;
                            assert!(form.warning().is_some());
                            assert!(form.preview_line().contains("price: number = 1"));
                            if kind == RefactorGenScene::ChangeSignatureTelex {
                                assert!(view.line_input.as_ref().unwrap().text().contains("giá"));
                            }
                        }
                        RefactorGenScene::ChangeSignaturePreview => {
                            use crate::state::refactor::Row;
                            let model = view.refactor.preview.as_ref().unwrap().test_model();
                            assert_eq!(model.plan().files.len(), 2);
                            assert_eq!(model.rows().iter().filter(|row| matches!(row, Row::Conflict(_))).count(), 2);
                        }
                        RefactorGenScene::ExtractComponentDialog => {
                            let session = view.refactor_gen.extract_component.as_ref().unwrap();
                            assert!(session.separate);
                            assert_eq!(session.path_text(), "src/ScorePanel.tsx");
                        }
                        RefactorGenScene::ExtractComponentTelex => {
                            assert!(view.line_input.as_ref().unwrap().text().contains("Điểm"));
                        }
                        RefactorGenScene::ReactConvertPreview => {
                            let model = view.refactor.preview.as_ref().unwrap().test_model();
                            let plan = model.plan();
                            assert_eq!(plan.files.len(), 1);
                            assert!(plan.files[0].key.path().ends_with("src/counter.tsx"));
                            assert!(plan.files[0].changes.iter().any(|change| change.text().contains("function Counter")));
                        }
                        RefactorGenScene::ReactConvertRefused => {
                            assert!(view.refactor.preview.is_none());
                            assert!(view.dialog.as_ref().unwrap().body.contains("componentDidUpdate"));
                        }
                        _ => {}
                    }
                });
                if let Some(selector) = match kind {
                    RefactorGenScene::SurroundPopupTs | RefactorGenScene::SurroundPopupTsx => {
                        Some("surround-with-popup")
                    }
                    RefactorGenScene::SurroundJsxLinked => None,
                    RefactorGenScene::PostfixPopup => Some("completion-popup"),
                    RefactorGenScene::PostfixChooser => Some("postfix-expression-popup"),
                    RefactorGenScene::SettingsPostfix => Some("settings-postfix-page"),
                    RefactorGenScene::GeneratePopup | RefactorGenScene::GenerateEmpty => {
                        Some("generate-popup")
                    }
                    RefactorGenScene::GenerateChecklist => Some("generate-checklist"),
                    RefactorGenScene::IntroduceFieldOptions => Some("introduce-field-options"),
                    RefactorGenScene::IntroduceFieldRename => None,
                    RefactorGenScene::ChangeSignatureDialog
                    | RefactorGenScene::ChangeSignatureTelex => Some("change-signature-dialog"),
                    RefactorGenScene::ChangeSignaturePreview => Some("refactor-preview"),
                    RefactorGenScene::SafeDeleteSymbol => Some("safe-delete-text-occurrences"),
                    RefactorGenScene::SafeDeleteFile => Some("safe-delete-importers"),
                    RefactorGenScene::ExtractComponentDialog
                    | RefactorGenScene::ExtractComponentTelex => Some("extract-component-dialog"),
                    RefactorGenScene::ReactConvertPreview => Some("refactor-preview"),
                    RefactorGenScene::ReactConvertRefused => Some("dialog-body"),
                } {
                    assert!(
                        work.bounds(selector).is_some(),
                        "{} missing {selector}",
                        scene.name
                    );
                }
            }
        }
        assert_eq!(count, 20);
    }
}
