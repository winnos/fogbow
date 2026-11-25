use std::{
    fs, io,
    path::{Path, PathBuf},
};

use tempest_ui::{git_fixture_commands::git, state::scenes::GitScene};

pub fn build(kind: GitScene, directory: &Path) -> io::Result<PathBuf> {
    match kind {
        GitScene::WorktreeTrust => {
            let worktree = directory.join("demo-repository");
            let project = worktree.join("packages/app");
            fs::create_dir_all(&project)?;
            fs::write(project.join("README.md"), "# Demo app\n")?;
            git(&worktree, &["init", "-b", "main"])?;
            git(&worktree, &["add", "--", "packages/app/README.md"])?;
            git(&worktree, &["commit", "-m", "Add demo app"])?;
            Ok(project)
        }
    }
}
