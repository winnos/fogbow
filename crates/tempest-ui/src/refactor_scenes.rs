use crate::{
    foundation::Foundation,
    refactor::Origin,
    state::{
        dialog::{Choice, Dialog},
        dock::ToolWindowId,
        refactor::{Conflict, EditPlan, Row, Sources, resolve_bytes},
        refactor_scenes::RefactorScene,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{Context, Window};
use std::{path::Path, rc::Rc, sync::Arc, time::Duration};
use tempest_lsp::code_action::{Action, EditSource};
use tempest_project::DocumentKey;
use tempest_text::Change;

impl Foundation {
    pub fn arrange_refactor_scene(
        &mut self,
        scene: RefactorScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dialog = match scene {
            RefactorScene::Conflicts => Dialog::refactor_conflicts(
                "src/services/cache.ts: Rename collides with the existing Cache type.\n\
                 src/session/store.ts: A change annotation requires confirmation."
                    .into(),
            ),
            RefactorScene::UndoConflict => Dialog::refactor_history(
                "Could not Undo all refactoring changes".into(),
                "Undo Others",
                Some("src/session/store.ts: Open document changed since the refactoring".into()),
            ),
            RefactorScene::Preview
            | RefactorScene::PreviewConflicts
            | RefactorScene::PreviewStale => {
                self.arrange_preview_scene(scene, window, cx);
                return;
            }
            RefactorScene::Intentions
            | RefactorScene::IntentionsTelex
            | RefactorScene::IntentionsMultiFile
            | RefactorScene::IntentionsUnavailable => {
                self.arrange_intentions_scene(scene, window, cx);
                return;
            }
        };
        self.replace_dialog(Some(dialog));
        cx.notify();
    }

    pub fn refactor_scene_ready(&self, scene: RefactorScene) -> bool {
        let choice = match scene {
            RefactorScene::Conflicts => Choice::RefactorAnyway,
            RefactorScene::UndoConflict => Choice::ReplayRefactorOthers,
            RefactorScene::Preview
            | RefactorScene::PreviewConflicts
            | RefactorScene::PreviewStale => {
                return self.dock.visible
                    && self.dock.active == ToolWindowId::RefactorPreview
                    && self.refactor.preview.is_some();
            }
            RefactorScene::Intentions
            | RefactorScene::IntentionsTelex
            | RefactorScene::IntentionsMultiFile
            | RefactorScene::IntentionsUnavailable => {
                return self
                    .intentions
                    .as_ref()
                    .is_some_and(|popup| popup.scene_ready());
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
        let anchor = buffer.line_to_byte(2);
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
        popup.preview = if scene == RefactorScene::IntentionsUnavailable {
            PreviewState::Unavailable
        } else {
            let plan = if scene == RefactorScene::IntentionsMultiFile {
                sample_preview(root, RefactorScene::Preview).ok()
            } else {
                let Some(key) = doc.key() else { return false };
                let sources = Sources::capture(&self.documents, |_| None);
                let change = if scene == RefactorScene::IntentionsTelex {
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
}

fn sample_preview(
    root: &Path,
    scene: RefactorScene,
) -> Result<EditPlan, Box<dyn std::error::Error>> {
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
