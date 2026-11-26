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
use std::path::Path;
use tempest_lsp::code_action::EditSource;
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
