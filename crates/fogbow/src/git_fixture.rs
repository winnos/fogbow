use std::{
    fs, io,
    path::{Path, PathBuf},
};

use fogbow_ui::{git_fixture_commands::git, state::scenes::GitScene};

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
            let remote = directory.join("Fogbow Demo.git");
            fs::create_dir_all(&source)?;
            fs::create_dir(&remote)?;
            git(&remote, &["init", "--bare", "-b", "main"])?;
            git(&source, &["init", "-b", "main"])?;
            fs::write(source.join("README.md"), "# Fogbow Demo\n")?;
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
        GitScene::Log | GitScene::RevisionDiff => build_log_repository(directory),
        GitScene::LogFiltered | GitScene::LogFilterTelex | GitScene::LogEmpty => {
            build_log_repository(directory)
        }
        GitScene::HistoryFile
        | GitScene::HistorySelection
        | GitScene::EditorMenuGit
        | GitScene::TreeMenuGit => build_log_repository(directory),
        GitScene::StashList | GitScene::StashDialog | GitScene::StashDropConfirm => {
            let root = directory.join("stash-repository");
            build_header(&root, "main")?;
            fs::write(
                root.join("README.md"),
                "# Atlas Web\n\nCache changes in progress.\n",
            )?;
            fs::write(root.join("cache-notes.txt"), "Check cache expiry.\n")?;
            git(&root, &["stash", "push", "-u", "-m", "Adjust cache expiry"])?;
            root.canonicalize()
        }
        GitScene::Annotate | GitScene::AnnotateHover => {
            fogbow_ui::prepare_git_annotate_fixture(directory)
        }
        GitScene::InlineAuthor => fogbow_ui::prepare_git_annotate_fixture(directory),
        GitScene::VersionControlSettings => Ok(directory.to_owned()),
        GitScene::VcsOperations | GitScene::VcsOperationsFiltered => {
            let root = directory.join("vcs-operations-repository");
            build_header(&root, "main")?;
            root.canonicalize()
        }
    }
}

pub fn build_log_repository(directory: &Path) -> io::Result<PathBuf> {
    let root = directory.join("log-repository");
    if root.join(".git").is_dir() {
        return root.canonicalize();
    }
    fs::create_dir_all(root.join("src/session"))?;
    git(&root, &["init", "-b", "main"])?;
    let authors = [
        "An Nguyen <an@example.invalid>",
        "Sam Rivera <sam@example.invalid>",
        "Jo Park <jo@example.invalid>",
    ];
    let commit = |month: usize, subject: &str, body: &str| {
        let date = format!(
            "{:04}-{:02}-15T12:00:00Z",
            2023 + month / 12,
            month % 12 + 1
        );
        git(
            &root,
            &[
                "commit",
                "--author",
                authors[month % authors.len()],
                "--date",
                &date,
                "-m",
                subject,
                "-m",
                body,
            ],
        )
    };
    let cache = root.join("src/cache.ts");
    let store = root.join("src/session/store.ts");
    let mut lines = [
        "export const capacity = 64;".to_owned(),
        "export const timeout = 100;".to_owned(),
        "export const retries = 1;".to_owned(),
        "export const warmup = 0;".to_owned(),
        "export const buckets = 2;".to_owned(),
    ];
    let settings = ["capacity", "timeout", "retries", "warmup", "buckets"];
    fs::write(
        &store,
        "export const session = new Map<string, string>();\n",
    )?;
    fs::write(
        root.join("src/session/read.ts"),
        "export const read = (key: string) => key;\n",
    )?;
    fs::write(&cache, format!("{}\n", lines.join("\n")))?;
    git(&root, &["add", "--", "src"])?;
    commit(
        0,
        "Add the session cache",
        "Store session entries in memory.",
    )?;
    for month in 1..=24 {
        let slot = month % settings.len();
        let setting = settings[slot];
        lines[slot] = format!("export const {setting} = {};", month + 20);
        fs::write(&cache, format!("{}\n", lines.join("\n")))?;
        git(&root, &["add", "--", "src/cache.ts"])?;
        commit(
            month,
            &format!("Tune cache {setting}"),
            "Adjust the default for the session workload.",
        )?;
    }
    git(
        &root,
        &["mv", "--", "src/session/read.ts", "src/session/lookup.ts"],
    )?;
    commit(
        25,
        "Rename the session lookup",
        "Use a name that matches the store API.",
    )?;
    git(&root, &["switch", "-c", "cache-warmup"])?;
    lines[3] = "export const warmup = 12;".to_owned();
    fs::write(&cache, format!("{}\n", lines.join("\n")))?;
    git(&root, &["add", "--", "src/cache.ts"])?;
    commit(
        26,
        "Warm the cache at startup",
        "Keep the first session lookup fast.",
    )?;
    git(&root, &["switch", "main"])?;
    fs::write(
        &store,
        "export const session = new Map<string, Uint8Array>();\n",
    )?;
    git(&root, &["add", "--", "src/session/store.ts"])?;
    commit(
        27,
        "Store encoded sessions",
        "Keep the cache entry size predictable.",
    )?;
    git(&root, &["merge", "--no-ff", "--no-commit", "cache-warmup"])?;
    commit(
        28,
        "Merge cache warmup",
        "Warm the session cache before serving the first request.",
    )?;
    git(&root, &["tag", "v1.4.0"])?;

    fs::write(
        &cache,
        format!("{}\n// Trial cache policy\n", lines.join("\n")),
    )?;
    fs::write(root.join("cache-notes.md"), "# Trial rollout\n")?;
    git(
        &root,
        &[
            "stash",
            "push",
            "--include-untracked",
            "-m",
            "Trial cache policy",
        ],
    )?;
    fs::write(
        &cache,
        format!("{}\n// Tune before rollout\n", lines.join("\n")),
    )?;
    root.canonicalize()
}

#[test]
fn log_repository_fixture_is_deterministic() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let left = build(GitScene::Log, first.path()).unwrap();
    let right = build(GitScene::RevisionDiff, second.path()).unwrap();
    let history = git(&left, &["log", "--all", "--format=%H"]).unwrap();
    assert_eq!(
        history,
        git(&right, &["log", "--all", "--format=%H"]).unwrap()
    );
    assert_eq!(
        git(&left, &["show", "-s", "--format=%P", "HEAD"])
            .unwrap()
            .split_whitespace()
            .count(),
        2
    );
    assert_eq!(
        git(&left, &["tag", "--points-at", "HEAD"]).unwrap(),
        "v1.4.0"
    );
    assert_eq!(
        git(&left, &["status", "--short"]).unwrap(),
        " M src/cache.ts"
    );
    assert_eq!(
        git(&left, &["show", "stash@{0}^3:cache-notes.md"]).unwrap(),
        "# Trial rollout"
    );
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
    assert_eq!(source.file_name().unwrap(), "Fogbow Demo.git");
    assert_eq!(
        git(&source, &["rev-parse", "--is-bare-repository"]).unwrap(),
        "true"
    );
    assert_eq!(
        git(&source, &["show", "HEAD:README.md"]).unwrap(),
        "# Fogbow Demo"
    );
    assert!(!source.with_extension("").exists());
}
