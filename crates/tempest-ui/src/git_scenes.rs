use std::path::Path;

use gpui::{Context, Window};

use crate::{
    foundation::Foundation,
    state::{
        dialog::Dialog,
        git::{Off, Repo},
        scenes::GitScene,
    },
};

impl Foundation {
    pub fn arrange_git_scene(
        &mut self,
        kind: GitScene,
        fixture: &Path,
        trust_directory: &Path,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match kind {
            GitScene::WorktreeTrust => {
                self.open_project(fixture.to_owned(), cx);
                self.begin_folder_trust(trust_directory.to_owned(), cx);
            }
        }
    }

    pub fn git_scene_ready(&self, kind: GitScene) -> bool {
        match kind {
            GitScene::WorktreeTrust => {
                matches!(self.git.state.repo, Repo::Off(Off::UntrustedWorktree(_)))
                    && self
                        .dialog
                        .as_ref()
                        .is_some_and(Dialog::is_repository_trust)
            }
        }
    }
}
