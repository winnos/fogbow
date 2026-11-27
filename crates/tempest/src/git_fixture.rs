use std::{
    fs, io,
    path::{Path, PathBuf},
};

use tempest_ui::{git_fixture_commands::git, state::scenes::GitScene};

pub fn build_header(root: &Path, branch: &str) -> io::Result<()> {
    fs::create_dir_all(root)?;
    fs::write(root.join("README.md"), "# Atlas Web\n")?;
    git(root, &["init", "-b", branch])?;
    git(root, &["add", "--", "README.md"])?;
    git(root, &["commit", "-m", "Add project README"])?;
    Ok(())
}

pub fn build(kind: GitScene, directory: &Path) -> io::Result<PathBuf> {
    match kind {
        GitScene::WorktreeTrust | GitScene::WidgetOff => {
            let worktree = directory.join("demo-repository");
            let project = worktree.join("packages/app");
            fs::create_dir_all(&project)?;
            fs::write(project.join("README.md"), "# Demo app\n")?;
            git(&worktree, &["init", "-b", "main"])?;
            git(&worktree, &["add", "--", "packages/app/README.md"])?;
            git(&worktree, &["commit", "-m", "Add demo app"])?;
            Ok(project)
        }
        GitScene::BranchesPopup
        | GitScene::BranchActions
        | GitScene::BranchNew
        | GitScene::SyncProgress
        | GitScene::SyncError => {
            let worktree = directory.join("branch-repository");
            let remote = directory.join("branch-remote.git");
            fs::create_dir_all(&worktree)?;
            git(&worktree, &["init", "-b", "main"])?;
            fs::write(worktree.join("README.md"), "# Branches example\n")?;
            git(&worktree, &["add", "--", "README.md"])?;
            git(&worktree, &["commit", "-m", "Add demo branches"])?;
            git(&worktree, &["branch", "feature/cache"])?;
            git(
                &worktree,
                &[
                    "init",
                    "--bare",
                    "-b",
                    "main",
                    remote.to_str().expect("UTF-8 scene path"),
                ],
            )?;
            let url = format!("file://{}", remote.display());
            git(&worktree, &["remote", "add", "origin", &url])?;
            git(
                &worktree,
                &["push", "origin", "main", "main:refs/heads/release"],
            )?;
            if kind == GitScene::SyncError {
                git(&worktree, &["branch", "--set-upstream-to=origin/main"])?;
                git(&worktree, &["switch", "-c", "incoming"])?;
                fs::write(worktree.join("README.md"), "# Incoming change\n")?;
                git(&worktree, &["commit", "-am", "Advance the remote branch"])?;
                git(&worktree, &["push", "origin", "incoming:refs/heads/main"])?;
                git(&worktree, &["switch", "main"])?;
            }
            worktree.canonicalize()
        }
        GitScene::GutterMarkers | GitScene::DiffSideBySide | GitScene::DiffUnified => {
            let worktree = directory.join("gutter-repository");
            fs::create_dir_all(&worktree)?;
            let path = worktree.join("cache.ts");
            let original = "const cacheName = 'default';\n\nfunction refresh(enabled: boolean) {\n  return enabled;\n}\n\nfunction flush() {\n  return 'old';\n}\n\nrefresh(true);\n\nconsole.info(cacheName);\n\nexport { refresh, flush };\n";
            fs::write(&path, original)?;
            git(&worktree, &["init", "-b", "main"])?;
            git(&worktree, &["add", "--", "cache.ts"])?;
            git(&worktree, &["commit", "-m", "Add cache example"])?;
            let staged = original.replace("'default'", "'local'");
            fs::write(&path, &staged)?;
            git(&worktree, &["add", "--", "cache.ts"])?;
            fs::write(
                &path,
                staged
                    .replace("enabled: boolean", "enabled: MissingFlag")
                    .replace("'old'", "'new'")
                    .replace("console.info(cacheName);\n", "")
                    .replace("export {", "const ready = true;\nexport {"),
            )?;
            worktree.canonicalize()
        }
        GitScene::HunkPopup => {
            let worktree = directory.join("hunk-repository");
            fs::create_dir_all(&worktree)?;
            let path = worktree.join("cache.ts");
            let original = "export async function readCache(key: string) {\n  const timeout = 100;\n  return read(key, timeout);\n}\n";
            fs::write(&path, original)?;
            git(&worktree, &["init", "-b", "main"])?;
            git(&worktree, &["add", "--", "cache.ts"])?;
            git(&worktree, &["commit", "-m", "Add cache reader"])?;
            fs::write(path, original.replace("timeout = 100", "timeout = 500"))?;
            worktree.canonicalize()
        }
        GitScene::MergeView | GitScene::MergeResolved => {
            let worktree = directory.join("merge-repository");
            fs::create_dir_all(&worktree)?;
            let path = worktree.join("cache.ts");
            let source = "export const timeout = 100;\n\nexport function cacheKey(id: string) {\n  const prefix = 'cache';\n  return `${prefix}:${id}`;\n}\n\nexport function fresh(savedAt: number, now: number) {\n  return now - savedAt < timeout;\n}\n\nexport const retries = 1;\n";
            git(&worktree, &["init", "-b", "main"])?;
            git(&worktree, &["config", "merge.conflictStyle", "diff3"])?;
            for (branch, content) in [
                (&[][..], source.to_owned()),
                (
                    &["switch", "-c", "incoming"][..],
                    source.replace("100;", "200;").replace("1;", "3;"),
                ),
                (
                    &["switch", "main"][..],
                    source.replace("100;", "150;").replace("1;", "2;"),
                ),
            ] {
                if !branch.is_empty() {
                    git(&worktree, branch)?;
                }
                fs::write(&path, content)?;
                git(&worktree, &["add", "--", "cache.ts"])?;
                git(&worktree, &["commit", "-m", "Update cache settings"])?;
            }
            if git(&worktree, &["merge", "incoming"]).is_ok()
                || git(&worktree, &["ls-files", "--unmerged", "--", "cache.ts"])?
                    .lines()
                    .count()
                    != 3
            {
                return Err(io::Error::other("Expected a cache.ts conflict"));
            }
            worktree.canonicalize()
        }
        GitScene::CloneDialog | GitScene::CloneProgress | GitScene::CloneInvalid => {
            let source = directory.join("source");
            let remote = directory.join("Tempest Demo.git");
            fs::create_dir_all(&source)?;
            fs::create_dir(&remote)?;
            git(&remote, &["init", "--bare", "-b", "main"])?;
            git(&source, &["init", "-b", "main"])?;
            fs::write(source.join("README.md"), "# Tempest Demo\n")?;
            git(&source, &["add", "--", "README.md"])?;
            git(&source, &["commit", "-m", "Add demo project"])?;
            let url = format!("file://{}", remote.display());
            git(&source, &["push", "--", &url, "main"])?;
            remote.canonicalize()
        }
        GitScene::CommitWindow | GitScene::CommitComposing | GitScene::CommitAmend => {
            let worktree = directory.join("commit-repository");
            fs::create_dir_all(&worktree)?;
            git(&worktree, &["init", "-b", "main"])?;
            let cache = worktree.join("cache.ts");
            let original = "export const timeout = 100;\nexport const retries = 1;\nexport const cacheName = 'default';\n";
            fs::write(&cache, original)?;
            git(&worktree, &["add", "--", "cache.ts"])?;
            git(&worktree, &["commit", "-m", "Add cache settings"])?;
            fs::write(&cache, original.replace("100", "200"))?;
            git(&worktree, &["add", "--", "cache.ts"])?;
            fs::write(
                &cache,
                original
                    .replace("100", "200")
                    .replace("1;", "3;")
                    .replace("'default'", "'local'"),
            )?;
            fs::write(worktree.join("notes.md"), "# Cache rollout\n")?;
            worktree.canonicalize()
        }
    }
}

#[test]
fn merge_scene_fixtures_leave_two_conflict_chunks() {
    for kind in [GitScene::MergeView, GitScene::MergeResolved] {
        let temporary = tempfile::tempdir().unwrap();
        let worktree = build(kind, temporary.path()).unwrap();
        let contents = fs::read_to_string(worktree.join("cache.ts")).unwrap();
        assert_eq!(contents.matches("<<<<<<< HEAD").count(), 2);
        assert_eq!(contents.matches(">>>>>>> incoming").count(), 2);
    }
}

#[test]
fn clone_scene_fixture_has_a_bare_local_source() {
    let temporary = tempfile::tempdir().unwrap();
    let source = build(GitScene::CloneProgress, temporary.path()).unwrap();
    assert_eq!(
        git(&source, &["rev-parse", "--is-bare-repository"]).unwrap(),
        "true"
    );
    assert_eq!(
        git(&source, &["show", "HEAD:README.md"]).unwrap(),
        "# Tempest Demo"
    );
    assert!(!source.with_extension("").exists());
}
