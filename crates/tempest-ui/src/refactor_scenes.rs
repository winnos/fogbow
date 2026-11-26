use crate::{
    foundation::Foundation,
    state::{
        dialog::{Choice, Dialog},
        refactor_scenes::RefactorScene,
    },
};
use gpui::{Context, Window};

impl Foundation {
    pub fn arrange_refactor_scene(
        &mut self,
        scene: RefactorScene,
        _window: &mut Window,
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
        };
        self.replace_dialog(Some(dialog));
        cx.notify();
    }

    pub fn refactor_scene_ready(&self, scene: RefactorScene) -> bool {
        let choice = match scene {
            RefactorScene::Conflicts => Choice::RefactorAnyway,
            RefactorScene::UndoConflict => Choice::ReplayRefactorOthers,
        };
        self.dialog.as_ref().is_some_and(|dialog| {
            dialog
                .buttons
                .last()
                .is_some_and(|button| button.choice == choice)
        })
    }
}
