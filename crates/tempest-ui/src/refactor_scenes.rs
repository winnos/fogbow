use crate::{
    foundation::Foundation,
    refactor::Origin,
    state::{
        dialog::{Choice, Dialog},
        dock::ToolWindowId,
        intention_bulb::Bulb,
        refactor::{Conflict, EditPlan, Row, Sources, resolve_bytes},
        refactor_scenes::RefactorScene,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{Context, Window};
use std::{path::Path, rc::Rc, sync::Arc, time::Duration};
use tempest_lsp::code_action::{Action, EditSource};
use tempest_project::DocumentKey;
use tempest_text::{Change, EditKind, Transaction};

impl Foundation {
    pub fn arrange_refactor_scene(
        &mut self,
        scene: RefactorScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dialog = match scene {
            RefactorScene::TreeMoveDialog
            | RefactorScene::TreeMoveDialogTelex
            | RefactorScene::TreeCopyDialog
            | RefactorScene::TreeMoveError => {
                self.arrange_move_scene(scene, window, cx);
                return;
            }
            RefactorScene::RefactorThis
            | RefactorScene::RefactorThisTelex
            | RefactorScene::RefactorThisMove
            | RefactorScene::RefactorScopeChooser
            | RefactorScene::RefactorUnavailable => {
                self.arrange_intentions_scene(scene, window, cx);
                return;
            }
            RefactorScene::RenameInPlace
            | RefactorScene::RenameInPlaceTelex
            | RefactorScene::RenameDialog
            | RefactorScene::RenameDialogTelex
            | RefactorScene::RenameUnavailable => {
                self.arrange_symbol_rename_scene(scene, window, cx);
                return;
            }
            RefactorScene::UndoConflict => Dialog::refactor_history(
                "Could not Undo all refactoring changes".into(),
                "Undo Others",
                Some("src/session/store.ts: Open document changed since the refactoring".into()),
            ),
            RefactorScene::Preview
            | RefactorScene::PreviewConflicts
            | RefactorScene::PreviewMove
            | RefactorScene::PreviewStale => {
                self.arrange_preview_scene(scene, window, cx);
                return;
            }
            RefactorScene::Intentions
            | RefactorScene::IntentionsTelex
            | RefactorScene::IntentionsMultiFile
            | RefactorScene::IntentionsUnavailable
            | RefactorScene::IntentionsEslint
            | RefactorScene::IntentionsEslintLoading
            | RefactorScene::IntentionBulb
            | RefactorScene::IntentionBulbError
            | RefactorScene::IntentionBulbClamped => {
                self.arrange_intentions_scene(scene, window, cx);
                return;
            }
        };
        self.replace_dialog(Some(dialog));
        cx.notify();
    }

    pub fn refactor_scene_ready(&self, scene: RefactorScene) -> bool {
        let choice = match scene {
            RefactorScene::TreeMoveDialog
            | RefactorScene::TreeMoveDialogTelex
            | RefactorScene::TreeCopyDialog
            | RefactorScene::TreeMoveError => return self.move_scene_ready(scene),
            RefactorScene::RefactorThis
            | RefactorScene::RefactorThisTelex
            | RefactorScene::RefactorThisMove
            | RefactorScene::RefactorScopeChooser => {
                return self
                    .intentions
                    .as_ref()
                    .is_some_and(|popup| popup.refactor_scene_ready());
            }
            RefactorScene::RefactorUnavailable => {
                return self
                    .dialog
                    .as_ref()
                    .is_some_and(|dialog| dialog.title == "Inline");
            }
            RefactorScene::RenameInPlace
            | RefactorScene::RenameInPlaceTelex
            | RefactorScene::RenameDialog
            | RefactorScene::RenameDialogTelex
            | RefactorScene::RenameUnavailable => return self.symbol_rename_scene_ready(scene),
            RefactorScene::UndoConflict => Choice::ReplayRefactorOthers,
            RefactorScene::Preview
            | RefactorScene::PreviewConflicts
            | RefactorScene::PreviewMove
            | RefactorScene::PreviewStale => {
                return self.dock.showing(ToolWindowId::RefactorPreview)
                    && self.refactor.preview.is_some();
            }
            RefactorScene::Intentions
            | RefactorScene::IntentionsTelex
            | RefactorScene::IntentionsMultiFile
            | RefactorScene::IntentionsUnavailable
            | RefactorScene::IntentionsEslint
            | RefactorScene::IntentionsEslintLoading => {
                return self
                    .intentions
                    .as_ref()
                    .is_some_and(|popup| popup.scene_ready());
            }
            RefactorScene::IntentionBulb | RefactorScene::IntentionBulbClamped => {
                return self.intention_bulb_scene_ready(Bulb::Available);
            }
            RefactorScene::IntentionBulbError => {
                return self.intention_bulb_scene_ready(Bulb::Error);
            }
        };
        self.dialog.as_ref().is_some_and(|dialog| {
            dialog
                .buttons
                .last()
                .is_some_and(|button| button.choice == choice)
        })
    }

    fn arrange_preview_scene(
        &mut self,
        scene: RefactorScene,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.canonical_file_operation_root.as_deref() else {
            return;
        };
        let Ok(plan) = sample_preview(root, scene) else {
            return;
        };
        let mut origin = Origin::new(&plan.label);
        origin.preview = true;
        self.start_refactor(plan, origin, cx);
        if let Some(panel) = self.refactor.preview.as_mut() {
            match scene {
                RefactorScene::Preview => {
                    panel.set_collapsed(1, true);
                    panel.toggle_row(Row::Edit { file: 0, change: 1 });
                }
                RefactorScene::PreviewStale => {
                    panel.changed("src/refactor/consumer.ts changed in the editor".into());
                }
                _ => (),
            }
        }
        let a = cx.global::<ThemeAdapter>();
        self.resize_dock(a.scales.metric.dock_height_default, a, window);
        if scene == RefactorScene::PreviewMove {
            self.hold_scene_caret(cx);
        }
    }

    fn arrange_intentions_scene(
        &mut self,
        scene: RefactorScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.canonical_file_operation_root.clone() else {
            return;
        };
        let path = root.join("src/refactor/consumer.ts");
        let path = if scene == RefactorScene::RefactorThisMove {
            root.join(crate::assist_scenes::SHAPES)
        } else {
            path
        };
        self.close_intentions(cx);
        self.open_document(path.clone(), cx);
        self.focus_editor(window, cx);
        cx.spawn(async move |this, cx| {
            for _ in 0..300 {
                if this
                    .update(cx, |this, cx| {
                        this.seed_intentions_scene(&root, &path, scene, cx)
                    })
                    .ok()
                    != Some(false)
                {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(10))
                    .await;
            }
        })
        .detach();
    }

    fn seed_intentions_scene(
        &mut self,
        root: &Path,
        path: &Path,
        scene: RefactorScene,
        cx: &mut Context<Self>,
    ) -> bool {
        use crate::{
            intentions::{IntentionsPopup, Prepared, PreviewState},
            state::input::{Composition, InputIdentity},
        };
        let Some(doc) = self
            .documents
            .active()
            .filter(|doc| doc.matches_file_path(path) && doc.file.is_some())
        else {
            return false;
        };
        let Some(buffer) = &doc.buffer else {
            return false;
        };
        if matches!(
            scene,
            RefactorScene::IntentionBulb
                | RefactorScene::IntentionBulbError
                | RefactorScene::IntentionBulbClamped
        ) {
            self.arrange_bulb_line(scene, cx);
            return true;
        }
        let anchor = buffer.line_to_byte(2);
        let anchor = if scene == RefactorScene::RefactorThisMove {
            let Some(caret) = buffer.serialize().find("area") else {
                return false;
            };
            caret
        } else {
            anchor
        };
        let mut popup = IntentionsPopup::new(
            doc.id,
            anchor,
            cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize,
        );
        let action = |kind: &str, title: &str, preferred| Action {
            kind: Some(kind.into()),
            title: title.into(),
            preferred,
            edit: None,
            command: None,
            raw: Arc::new(serde_json::Value::Null),
        };
        use crate::{
            refactor_popup::Mode,
            state::{intentions::ActionList, refactor_menu::Family},
        };
        match scene {
            RefactorScene::RefactorUnavailable => {
                self.refactor_unavailable(Family::Inline, cx);
                return true;
            }
            RefactorScene::RefactorThis
            | RefactorScene::RefactorThisTelex
            | RefactorScene::RefactorThisMove
            | RefactorScene::RefactorScopeChooser => {
                popup.mode = Mode::Refactor;
                if scene == RefactorScene::RefactorThisMove {
                    popup.list.refactor_families = true;
                    popup.list.replace(
                        vec![
                            crate::assist_scenes::move_to_file_action(),
                            action("refactor.move.newFile", "Move to a new file", false),
                        ],
                        "",
                    );
                    popup.preview = PreviewState::Hint(crate::state::move_symbol::HINT);
                    self.select_at(anchor, false, false, cx);
                    self.intentions = Some(popup);
                    self.hold_scene_caret(cx);
                    cx.notify();
                    return true;
                }
                let function = "refactor.extract.function";
                if scene == RefactorScene::RefactorScopeChooser {
                    popup.list = ActionList::new(
                        cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize,
                        true,
                    );
                    popup.list.replace(
                        vec![
                            action(function, "Extract to inner function", false),
                            action(function, "Extract to enclosing function", false),
                            action(function, "Extract to module scope", false),
                        ],
                        "",
                    );
                } else {
                    popup.list.refactor_families = true;
                    popup.list.rename = true;
                    popup.list.replace(
                        vec![
                            action("refactor.extract.constant", "Extract to constant", false),
                            action(function, "Extract to function", false),
                            action("refactor.extract.type", "Extract to type alias", false),
                            action(
                                "refactor.rewrite.function.arrow",
                                "Convert to arrow function",
                                false,
                            ),
                        ],
                        "",
                    );
                }
                if scene == RefactorScene::RefactorThisTelex {
                    let input = &mut popup.input;
                    input.composition = Some(Composition::replace(
                        &input.buffer,
                        &input.selections,
                        (InputIdentity::LineInput, input.revision),
                        None,
                        None,
                        "tiếng",
                        None,
                    ));
                }
                self.intentions = Some(popup);
                self.reset_caret(cx);
                return true;
            }
            _ => {}
        }
        let actions = match scene {
            RefactorScene::IntentionsTelex => {
                let input = &mut popup.input;
                input.composition = Some(Composition::replace(
                    &input.buffer,
                    &input.selections,
                    (InputIdentity::LineInput, input.revision),
                    None,
                    None,
                    "tiếng",
                    None,
                ));
                vec![action("quickfix", "Add Vietnamese label ‘tiếng’", true)]
            }
            RefactorScene::IntentionsMultiFile => vec![action(
                "refactor.rewrite.export.default",
                "Update score references",
                false,
            )],
            RefactorScene::IntentionsUnavailable => vec![action(
                "refactor.rewrite.arrow",
                "Convert to arrow function",
                false,
            )],
            RefactorScene::IntentionsEslint | RefactorScene::IntentionsEslintLoading => {
                vec![action("quickfix", "Add explicit return type", true)]
            }
            _ => vec![
                action("quickfix", "Add explicit return type", true),
                action("quickfix", "Add missing return annotation", false),
                action(
                    "refactor.extract.function",
                    "Extract to function in module scope",
                    false,
                ),
                action("refactor.rewrite.arrow", "Convert to arrow function", false),
                action("source.organizeImports", "Organize imports", false),
            ],
        };
        popup.list.replace(actions, &popup.input.text());
        let eslint_edit = if scene == RefactorScene::IntentionsEslint {
            use crate::{eslint_actions::FIX_ALL, state::intentions::EslintAction};
            let edit = tempest_format::TextEdit {
                range: anchor..anchor + "export function namedExample()".len(),
                text: "export const namedExample = () =>".into(),
            };
            let suggestion = tempest_format::TextEdit {
                range: anchor..anchor,
                text: "/** Returns the named example. */\n".into(),
            };
            popup.list.replace_eslint(
                [
                    ("Fix func-style: Use a function expression", edit.clone()),
                    ("Document namedExample", suggestion),
                    (FIX_ALL, edit.clone()),
                ]
                .into_iter()
                .enumerate()
                .map(|(index, (title, fix))| EslintAction {
                    identity: format!("eslint:{index}"),
                    title: title.into(),
                    fix,
                })
                .collect(),
                "",
            );
            let index = 1;
            popup
                .list
                .select(index, &popup.list.entry(index).identity());
            Some(edit)
        } else {
            if scene == RefactorScene::IntentionsEslintLoading {
                popup.list.begin_eslint();
            }
            None
        };
        popup.preview = if scene == RefactorScene::IntentionsUnavailable {
            PreviewState::Unavailable
        } else {
            let plan = if scene == RefactorScene::IntentionsMultiFile {
                sample_preview(root, RefactorScene::Preview).ok()
            } else {
                let Some(key) = doc.key() else { return false };
                let sources = Sources::capture(&self.documents, |_| None);
                let change = if let Some(edit) = eslint_edit {
                    Change::new(edit.range, edit.text)
                } else if scene == RefactorScene::IntentionsTelex {
                    Change::new(anchor..anchor, "const label = \"tiếng\";\n\n")
                } else {
                    let offset = anchor + "export function namedExample()".len();
                    Change::new(offset..offset, ": string")
                };
                resolve_bytes(key, None, vec![change], &sources, root).ok()
            };
            let Some(plan) = plan else { return false };
            PreviewState::Ready(Rc::new(Prepared::new(plan)))
        };
        self.intentions = Some(popup);
        self.reset_caret(cx);
        true
    }

    fn arrange_bulb_line(&mut self, scene: RefactorScene, cx: &mut Context<Self>) {
        use crate::state::diagnostics::{Diagnostic, Severity};
        let doc = self.documents.active().unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let start = buffer.line_to_byte(3);
        let end = buffer.line_to_byte(4) - 1;
        let error = scene == RefactorScene::IntentionBulbError;
        let text = match scene {
            RefactorScene::IntentionBulbError => Some("  return missingName;".into()),
            RefactorScene::IntentionBulbClamped => {
                Some(format!("  return \"{}\";", "Tempest ".repeat(48)))
            }
            _ => None,
        };
        if let Some(text) = text {
            let selections = doc.selections.clone();
            self.apply_editor_transaction(
                Transaction::new(
                    vec![Change::new(start..end, text)],
                    selections.clone(),
                    selections,
                ),
                EditKind::Isolated,
                cx,
            );
        }
        self.select_at(start + "  return ".len(), false, false, cx);
        let doc = self
            .documents
            .get_mut(self.documents.active.unwrap())
            .unwrap();
        if error {
            Arc::make_mut(&mut doc.diagnostics.entries).push(Diagnostic {
                server: tempest_lsp::lifecycle::ServerId(0),
                range: start + "  return ".len()..start + "  return missingName".len(),
                severity: Severity::Error,
                unnecessary: false,
                deprecated: false,
                source: Some("typescript".into()),
                code: Some("2304".into()),
                message: "Cannot find name 'missingName'.".into(),
            });
        }
        let (document, version) = (doc.id, doc.version);
        self.seed_intention_bulb_scene(
            document,
            version,
            if error { Bulb::Error } else { Bulb::Available },
        );
    }
}

fn sample_preview(
    root: &Path,
    scene: RefactorScene,
) -> Result<EditPlan, Box<dyn std::error::Error>> {
    if scene == RefactorScene::PreviewMove {
        return sample_move_preview(root);
    }
    let mut plan = EditPlan::empty("Rename score to calculateScore", EditSource::Inline, root)?;
    let sources = Sources::default();
    for path in [
        "src/refactor/consumer.ts",
        "src/refactor/library/operations.ts",
        "src/util.js",
    ] {
        let path = root.join(path);
        let key = DocumentKey::new(&path)?;
        let before = std::fs::read_to_string(&path)?;
        let mut changes: Vec<_> = before
            .match_indices("score")
            .map(|(start, name)| Change::new(start..start + name.len(), "calculateScore"))
            .collect();
        if changes.is_empty() {
            changes.push(Change::new(
                before.len()..before.len(),
                "export { calculateScore } from \"./refactor/library/operations.js\";\n",
            ));
        }
        let file = resolve_bytes(&key, None, changes, &sources, root)?;
        plan.files.extend(file.files);
        plan.conflicts.extend(file.conflicts);
    }
    if scene == RefactorScene::PreviewConflicts {
        plan.conflicts.extend([
            Conflict {
                blocking: true,
                path: root.join("src/refactor/library/operations.ts"),
                reason: "calculateScore already exists in this scope".into(),
            },
            Conflict {
                blocking: false,
                path: root.join("src/refactor/consumer.ts"),
                reason: "Review the changes to the public export".into(),
            },
        ]);
    }
    Ok(plan)
}

pub(crate) fn sample_move_preview(root: &Path) -> Result<EditPlan, Box<dyn std::error::Error>> {
    use tempest_lsp::{
        lifecycle::Encoding,
        sync::{Range, path_to_uri},
        workspace_edit::{Operation, TextEdit, WorkspaceEdit},
    };
    use tempest_text::Buffer;

    let source = root.join(crate::assist_scenes::SHAPES);
    let consumer = root.join("src/edit-assist/usage.ts");
    let declaration = std::fs::read_to_string(&source)?;
    let usage = std::fs::read_to_string(&consumer)?;
    let encoding = Encoding::Utf16;
    let edit = |uri, before: &str, bytes: std::ops::Range<usize>, new_text: String| {
        let buffer = Buffer::new(before);
        Operation::Edit {
            uri,
            version: None,
            edits: vec![TextEdit {
                range: Range {
                    start: encoding.position(&buffer, bytes.start),
                    end: encoding.position(&buffer, bytes.end),
                },
                new_text,
                annotation: None,
            }],
        }
    };
    let Some(import) = usage.find("./shapes.js") else {
        return Err("Move preview consumer must import from shapes.ts".into());
    };
    let destination = format!("{}/src/edit-assist/area.ts", path_to_uri(root)?);
    let workspace_edit = WorkspaceEdit {
        operations: vec![
            edit(
                path_to_uri(source)?,
                &declaration,
                0..declaration.len(),
                String::new(),
            ),
            edit(
                path_to_uri(consumer)?,
                &usage,
                import..import + "./shapes.js".len(),
                "./area.js".into(),
            ),
            Operation::Create {
                uri: destination.clone(),
                overwrite: false,
                ignore_if_exists: false,
            },
            edit(destination, "", 0..0, declaration.clone()),
        ],
        ..Default::default()
    };
    let mut plan = crate::state::refactor::resolve_with_source(
        &workspace_edit,
        encoding,
        &Sources::default(),
        root,
        EditSource::TsserverRequest,
    )?;
    plan.label = "Move area to area.ts".into();
    Ok(plan)
}
