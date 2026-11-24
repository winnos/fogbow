use std::{
    ffi::OsStr,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use tempest_git::{
    Entry, GitError, ParkFileStatus, ParkSelection, ParkStore, RestoreOutcome, ThreeWay,
};

use crate::support::Fixture;

fn fixture() -> Fixture {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("f"), "base\n").unwrap();
    fixture.commit_all("base");
    fixture
}

fn app_support(fixture: &Fixture) -> PathBuf {
    fixture.settings.join("app-support")
}

fn store_dir(fixture: &Fixture) -> PathBuf {
    let parent = app_support(fixture).join("parked-changes");
    let mut dirs = fs::read_dir(parent).unwrap();
    let root = dirs.next().unwrap().unwrap().path();
    assert!(dirs.next().is_none());
    root
}

fn paths(names: &[&str]) -> ParkSelection {
    ParkSelection::Paths(names.iter().map(PathBuf::from).collect())
}

#[test]
fn park_preserves_staged_bytes_missing_from_the_worktree() {
    let fixture = fixture();
    let file = fixture.root.join("f");
    fs::write(&file, "staged\n").unwrap();
    fixture.git(&["add", "f"]);
    fs::write(&file, "base\n").unwrap();
    fs::write(fixture.root.join("other"), "other change\n").unwrap();
    let repo = fixture.open(&fixture.root);
    let store = ParkStore::open(&app_support(&fixture), &repo).unwrap();
    let result = store.save("changes", paths(&["other", "f"]));
    assert_eq!(fixture.git(&["show", ":f"]), b"staged\n");
    assert!(matches!(result, Err(GitError::Park(_))), "{result:?}");
    assert_eq!(fs::read(&file).unwrap(), b"base\n");
    assert_eq!(
        fs::read(fixture.root.join("other")).unwrap(),
        b"other change\n"
    );
    assert!(store.list().unwrap().is_empty());
}

#[test]
fn failed_reverse_check_does_not_publish_a_park_entry() {
    let fixture = fixture();
    let file = fixture.root.join("f");
    fs::write(&file, "captured\n").unwrap();
    let launcher = std::env::split_paths(&fixture.path_env)
        .next()
        .unwrap()
        .join("git.body");
    let original = fs::read_to_string(&launcher).unwrap();
    fs::write(
        &launcher,
        format!("for arg in \"$@\"; do\n  if [ \"$arg\" = --check ]; then printf 'new edit\\n' > f; fi\ndone\n{original}"),
    ).unwrap();
    let repo = fixture.open(&fixture.root);
    let store = ParkStore::open(&app_support(&fixture), &repo).unwrap();
    let result = store.save("changes", paths(&["f"]));
    assert!(matches!(result, Err(GitError::Failed { .. })), "{result:?}");
    assert_eq!(fs::read(&file).unwrap(), b"new edit\n");
    assert!(store.list().unwrap().is_empty());
}

#[test]
fn parks_modified_and_untracked_files_and_cleans_the_worktree() {
    let fixture = fixture();
    fs::write(fixture.root.join("f"), "park this\n").unwrap();
    fixture.git(&["add", "f"]);
    fs::write(fixture.root.join("new name"), "new\n").unwrap();
    let repo = fixture.open(&fixture.root);
    let store = ParkStore::open(&app_support(&fixture), &repo).unwrap();
    let entry = store.save("changes", paths(&["f", "new name"])).unwrap();
    assert_eq!(entry.version, 1);
    assert_eq!(entry.branch.as_deref(), Some("main"));
    assert!(entry.base.is_some());
    assert_eq!(entry.files[0].path, Path::new("f"));
    assert_eq!(entry.files[0].status, ParkFileStatus::Modified);
    assert_eq!(entry.files[1].path, Path::new("new name"));
    assert_eq!(entry.files[1].status, ParkFileStatus::Added);
    assert_eq!(store.list().unwrap(), std::slice::from_ref(&entry));
    assert!(fixture.git(&["status", "--porcelain=v2"]).is_empty());
    let patch = store_dir(&fixture).join(entry.id).join("changes.patch");
    fixture.git(&[OsStr::new("apply"), patch.as_os_str()]);
    assert_eq!(fs::read(fixture.root.join("f")).unwrap(), b"park this\n");
    assert_eq!(fs::read(fixture.root.join("new name")).unwrap(), b"new\n");
}

#[test]
fn parks_a_binary_file() {
    let fixture = fixture();
    let file = fixture.root.join("bin");
    fs::write(&file, b"old\0binary").unwrap();
    fixture.commit_all("add binary");
    fs::write(&file, b"new\0binary").unwrap();
    let repo = fixture.open(&fixture.root);
    let store = ParkStore::open(&app_support(&fixture), &repo).unwrap();
    let entry = store.save("binary", paths(&["bin"])).unwrap();
    assert!(entry.files[0].binary);
    assert_eq!(fs::read(&file).unwrap(), b"old\0binary");
    let patch = store_dir(&fixture).join(entry.id).join("changes.patch");
    fixture.git(&[OsStr::new("apply"), patch.as_os_str()]);
    assert_eq!(fs::read(&file).unwrap(), b"new\0binary");
}

#[test]
fn parks_selected_hunks_and_leaves_the_rest() {
    let fixture = fixture();
    let text = (1..=50).map(|n| format!("line {n}\n")).collect::<String>();
    let file = fixture.root.join("f");
    fs::write(&file, &text).unwrap();
    fixture.commit_all("lines");
    let first = ("line 5\n", "line 5\ninserted\n");
    let middle = ("line 25\n", "middle\n");
    let last = ("line 45\n", "last\n");
    let modified = text
        .replace(first.0, first.1)
        .replace(middle.0, middle.1)
        .replace(last.0, last.1);
    fs::write(&file, &modified).unwrap();
    let repo = fixture.open(&fixture.root);
    let store = ParkStore::open(&app_support(&fixture), &repo).unwrap();
    let entry = store
        .save(
            "hunks",
            ParkSelection::Hunks {
                file: "f".into(),
                hunks: vec![0, 2],
            },
        )
        .unwrap();
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        text.replace(middle.0, middle.1)
    );
    let patch = store_dir(&fixture).join(entry.id).join("changes.patch");
    fixture.git(&[OsStr::new("apply"), patch.as_os_str()]);
    assert_eq!(fs::read_to_string(&file).unwrap(), modified);
}

#[test]
fn keeps_the_entry_when_the_revert_fails() {
    struct WritableOnDrop(PathBuf);
    impl Drop for WritableOnDrop {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700));
        }
    }
    let fixture = fixture();
    let directory = fixture.root.join("readonly");
    fs::create_dir(&directory).unwrap();
    let file = directory.join("new");
    fs::write(&file, "cannot remove\n").unwrap();
    let tracked = fixture.root.join("f");
    fs::write(&tracked, "also keep this\n").unwrap();
    fixture.git(&["add", "f"]);
    let _guard = WritableOnDrop(directory.clone());
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o500)).unwrap();
    let repo = fixture.open(&fixture.root);
    let store = ParkStore::open(&app_support(&fixture), &repo).unwrap();
    let result = store.save("keep this", paths(&["f", "readonly/new"]));
    assert!(result.is_err(), "{result:?}");
    let entries = store.list().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "keep this");
    let patch = store_dir(&fixture)
        .join(&entries[0].id)
        .join("changes.patch");
    assert!(fs::read(patch).unwrap().ends_with(b"+cannot remove\n"));
    assert_eq!(fs::read(&file).unwrap(), b"cannot remove\n");
    assert_eq!(fs::read(tracked).unwrap(), b"also keep this\n");
    assert_eq!(fixture.git(&["show", ":f"]), b"also keep this\n");
}

#[test]
fn lists_entries_newest_first() {
    let fixture = fixture();
    let repo = fixture.open(&fixture.root);
    let store = ParkStore::open(&app_support(&fixture), &repo).unwrap();
    fs::write(fixture.root.join("f"), "one\n").unwrap();
    let first = store.save("first", paths(&["f"])).unwrap();
    fs::write(fixture.root.join("f"), "two\n").unwrap();
    let second = store.save("second", paths(&["f"])).unwrap();
    assert_eq!(store.list().unwrap(), [second, first]);
}

#[test]
fn drops_an_entry_and_its_files() {
    let fixture = fixture();
    let repo = fixture.open(&fixture.root);
    let store = ParkStore::open(&app_support(&fixture), &repo).unwrap();
    fs::write(fixture.root.join("f"), "changed\n").unwrap();
    let entry = store.save("delete me", paths(&["f"])).unwrap();
    let dir = store_dir(&fixture).join(&entry.id);
    assert!(dir.join("meta.json").is_file());
    assert!(dir.join("changes.patch").is_file());
    assert!(store.drop("../").is_err());
    store.drop(&entry.id).unwrap();
    assert!(!dir.exists());
    assert!(store.list().unwrap().is_empty());
}

#[test]
fn shares_entries_between_worktrees_of_one_repository() {
    let fixture = fixture();
    let linked = fixture.root.with_file_name("linked");
    fixture.git(&[
        OsStr::new("worktree"),
        OsStr::new("add"),
        OsStr::new("-b"),
        OsStr::new("linked"),
        linked.as_os_str(),
    ]);
    let repo = fixture.open(&fixture.root);
    let store = ParkStore::open(&app_support(&fixture), &repo).unwrap();
    fs::write(fixture.root.join("f"), "changed\n").unwrap();
    let entry = store.save("from main", paths(&["f"])).unwrap();
    let linked_repo = fixture.open(&linked);
    let linked_store = ParkStore::open(&app_support(&fixture), &linked_repo).unwrap();
    assert_eq!(linked_store.list().unwrap(), [entry]);
}

#[test]
fn creates_private_directories() {
    let fixture = fixture();
    let repo = fixture.open(&fixture.root);
    let store = ParkStore::open(&app_support(&fixture), &repo).unwrap();
    fs::write(fixture.root.join("f"), "changed\n").unwrap();
    let entry = store.save("private", paths(&["f"])).unwrap();
    let root = store_dir(&fixture);
    for dir in [
        root.parent().unwrap().to_owned(),
        root.clone(),
        root.join(entry.id),
    ] {
        assert_eq!(
            fs::metadata(dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
}

#[test]
fn survives_git_stash_clear() {
    let fixture = fixture();
    let repo = fixture.open(&fixture.root);
    let store = ParkStore::open(&app_support(&fixture), &repo).unwrap();
    fs::write(fixture.root.join("f"), "stash this\n").unwrap();
    fixture.git(&["stash", "push"]);
    fs::write(fixture.root.join("f"), "park this\n").unwrap();
    let entry = store.save("parked", paths(&["f"])).unwrap();
    fixture.git(&["stash", "clear"]);
    assert!(fixture.git(&["stash", "list"]).is_empty());
    assert_eq!(store.list().unwrap(), [entry]);
}

#[test]
fn restores_cleanly_and_removes_the_entry_when_asked() {
    let fixture = fixture();
    let repo = fixture.open(&fixture.root);
    let store = ParkStore::open(&app_support(&fixture), &repo).unwrap();
    fs::write(fixture.root.join("f"), "changed\n").unwrap();
    fs::write(fixture.root.join("new"), b"binary\0bytes").unwrap();
    let entry = store.save("restore", paths(&["f", "new"])).unwrap();
    assert!(matches!(
        store.restore(&entry.id, true),
        RestoreOutcome::Clean
    ));
    assert_eq!(fs::read(fixture.root.join("f")).unwrap(), b"changed\n");
    assert_eq!(
        fs::read(fixture.root.join("new")).unwrap(),
        b"binary\0bytes"
    );
    assert!(fixture.git(&["diff", "--cached"]).is_empty());
    assert!(!store_dir(&fixture).join(entry.id).exists());
}

#[test]
fn keeps_the_entry_after_a_clean_restore_by_default() {
    let fixture = fixture();
    let repo = fixture.open(&fixture.root);
    let store = ParkStore::open(&app_support(&fixture), &repo).unwrap();
    fs::write(fixture.root.join("f"), "changed\n").unwrap();
    let entry = store.save("keep", paths(&["f"])).unwrap();
    assert!(matches!(
        store.restore(&entry.id, false),
        RestoreOutcome::Clean
    ));
    assert_eq!(fs::read(fixture.root.join("f")).unwrap(), b"changed\n");
    assert_eq!(store.list().unwrap(), [entry]);
}

fn diverged(fixture: &Fixture, store: &ParkStore<'_>) -> String {
    fs::write(fixture.root.join("f"), "parked\n").unwrap();
    let entry = store.save("diverged", paths(&["f"])).unwrap();
    fs::write(fixture.root.join("f"), "current\n").unwrap();
    fixture.commit_all("diverge");
    entry.id
}

#[test]
fn restore_over_diverged_content_reports_conflicted_paths() {
    let fixture = fixture();
    let repo = fixture.open(&fixture.root);
    let store = ParkStore::open(&app_support(&fixture), &repo).unwrap();
    let id = diverged(&fixture, &store);
    let outcome = store.restore(&id, true);
    assert!(
        matches!(outcome, RestoreOutcome::Conflicted { ref paths } if paths == &[Path::new("f")]),
        "{outcome:?}"
    );
    assert_eq!(store.list().unwrap()[0].id, id);
}

#[test]
fn conflicted_restore_exposes_three_way_stages() {
    let fixture = fixture();
    let repo = fixture.open(&fixture.root);
    let store = ParkStore::open(&app_support(&fixture), &repo).unwrap();
    let id = diverged(&fixture, &store);
    assert!(matches!(
        store.restore(&id, false),
        RestoreOutcome::Conflicted { .. }
    ));
    let status = repo.status().unwrap();
    let [entry @ Entry::Conflicted { stages, .. }] = status.entries.as_slice() else {
        panic!("expected one unmerged index path, got {:?}", status.entries);
    };
    for (name, expected) in [
        (":1:f", b"base\n".as_slice()),
        (":2:f", b"current\n"),
        (":3:f", b"parked\n"),
    ] {
        assert_eq!(fixture.git(&["show", name]), expected);
    }
    assert!(stages.iter().all(Option::is_some));
    assert!(matches!(
        repo.conflict_three_way(entry).unwrap(),
        ThreeWay::Regions(_)
    ));
}

#[test]
fn removes_the_entry_after_a_clean_three_way_restore() {
    let fixture = fixture();
    let file = fixture.root.join("f");
    fs::write(&file, "one\ntwo\nthree\nfour\nfive\n").unwrap();
    fixture.commit_all("lines");
    let repo = fixture.open(&fixture.root);
    let store = ParkStore::open(&app_support(&fixture), &repo).unwrap();
    fs::write(&file, "parked\ntwo\nthree\nfour\nfive\n").unwrap();
    let entry = store.save("merge", paths(&["f"])).unwrap();
    fs::write(&file, "one\ntwo\ncurrent\nfour\nfive\n").unwrap();
    fixture.commit_all("diverge in the context of the patch");
    let patch = store_dir(&fixture).join(&entry.id).join("changes.patch");
    assert!(
        !fixture
            .git_output(&[
                OsStr::new("apply"),
                OsStr::new("--check"),
                patch.as_os_str()
            ])
            .status
            .success()
    );
    assert!(matches!(
        store.restore(&entry.id, true),
        RestoreOutcome::Clean
    ));
    assert_eq!(
        fs::read(&file).unwrap(),
        b"parked\ntwo\ncurrent\nfour\nfive\n"
    );
    assert!(store.list().unwrap().is_empty());
}

#[test]
fn failed_restore_changes_nothing() {
    let fixture = fixture();
    fs::write(fixture.root.join("f"), "parked\n").unwrap();
    fs::write(fixture.root.join("second"), "another change\n").unwrap();
    fixture.git(&["add", "-N", "second"]);
    let patch = String::from_utf8(fixture.git(&["diff", "--binary", "--full-index"])).unwrap();
    let base = String::from_utf8(fixture.git(&["rev-parse", "HEAD:f"])).unwrap();
    let patch = patch.replace(base.trim(), &"1".repeat(base.trim().len()));
    fixture.git(&["reset", "--hard", "HEAD"]);
    let repo = fixture.open(&fixture.root);
    let store = ParkStore::open(&app_support(&fixture), &repo).unwrap();
    let entry = store.import("missing base blob", patch.as_bytes()).unwrap();
    fs::write(fixture.root.join("f"), "incompatible\n").unwrap();
    fixture.commit_all("diverge");
    let index = fs::read(fixture.root.join(".git/index")).unwrap();
    let outcome = store.restore(&entry.id, true);
    assert!(matches!(outcome, RestoreOutcome::Failed(_)), "{outcome:?}");
    assert_eq!(fs::read(fixture.root.join("f")).unwrap(), b"incompatible\n");
    assert!(!fixture.root.join("second").exists());
    assert_eq!(fs::read(fixture.root.join(".git/index")).unwrap(), index);
    assert_eq!(store.list().unwrap(), [entry]);
}

#[test]
fn imports_an_external_patch_and_restores_it() {
    let fixture = fixture();
    let repo = fixture.open(&fixture.root);
    let store = ParkStore::open(&app_support(&fixture), &repo).unwrap();
    let patch = b"--- a/f\n+++ b/f\n@@ -1 +1 @@\n-base\n+imported\n";
    let entry = store.import("external", patch).unwrap();
    assert_eq!(entry.base, None);
    assert_eq!(entry.files[0].path, Path::new("f"));
    assert_eq!(entry.files[0].status, ParkFileStatus::Modified);
    assert_eq!(fs::read(fixture.root.join("f")).unwrap(), b"base\n");
    assert_eq!(
        fs::read(store_dir(&fixture).join(&entry.id).join("changes.patch")).unwrap(),
        patch
    );
    assert!(matches!(
        store.restore(&entry.id, false),
        RestoreOutcome::Clean
    ));
    assert_eq!(fs::read(fixture.root.join("f")).unwrap(), b"imported\n");
}

#[test]
fn rejects_a_malformed_patch() {
    let fixture = fixture();
    let repo = fixture.open(&fixture.root);
    let store = ParkStore::open(&app_support(&fixture), &repo).unwrap();
    assert!(
        store
            .import("malformed", b"diff --git a/f b/f\n@@ -1 +1 @@\n")
            .is_err()
    );
    assert!(store.list().unwrap().is_empty());
    assert_eq!(fs::read(fixture.root.join("f")).unwrap(), b"base\n");
}

#[test]
fn parks_a_deletion_and_a_rename_and_restores_both() {
    let fixture = fixture();
    fs::write(fixture.root.join("gone"), "delete me\n").unwrap();
    fs::write(fixture.root.join("old"), "move me\n").unwrap();
    fixture.commit_all("more");
    fixture.git(&["rm", "--quiet", "gone"]);
    fixture.git(&["mv", "old", "new"]);
    let repo = fixture.open(&fixture.root);
    let store = ParkStore::open(&app_support(&fixture), &repo).unwrap();
    let entry = store.save("moves", paths(&["gone", "new"])).unwrap();
    let statuses: Vec<_> = entry
        .files
        .iter()
        .map(|file| (file.path.clone(), file.status))
        .collect();
    assert_eq!(
        statuses,
        [
            (PathBuf::from("gone"), ParkFileStatus::Deleted),
            (PathBuf::from("new"), ParkFileStatus::Renamed),
        ]
    );
    assert!(fixture.git(&["status", "--porcelain=v2"]).is_empty());
    assert_eq!(fs::read(fixture.root.join("gone")).unwrap(), b"delete me\n");
    assert_eq!(fs::read(fixture.root.join("old")).unwrap(), b"move me\n");
    assert!(!fixture.root.join("new").exists());

    assert!(matches!(
        store.restore(&entry.id, true),
        RestoreOutcome::Clean
    ));
    assert!(!fixture.root.join("gone").exists());
    assert!(!fixture.root.join("old").exists());
    assert_eq!(fs::read(fixture.root.join("new")).unwrap(), b"move me\n");
    assert!(store.list().unwrap().is_empty());
}

#[test]
fn refuses_a_selection_without_changes_and_stores_nothing() {
    let fixture = fixture();
    fs::write(fixture.root.join("other"), "unselected\n").unwrap();
    let repo = fixture.open(&fixture.root);
    let store = ParkStore::open(&app_support(&fixture), &repo).unwrap();
    assert!(matches!(
        store.save("nothing", paths(&["f"])),
        Err(tempest_git::GitError::Park(message)) if message.contains("no changes")
    ));
    assert!(store.list().unwrap().is_empty());
    assert_eq!(
        fs::read(fixture.root.join("other")).unwrap(),
        b"unselected\n"
    );
}

#[test]
fn refuses_a_conflicted_path_and_leaves_the_merge_untouched() {
    let fixture = fixture();
    fixture.git(&["switch", "--quiet", "-c", "other"]);
    fs::write(fixture.root.join("f"), "theirs\n").unwrap();
    fixture.commit_all("theirs");
    fixture.git(&["switch", "--quiet", "main"]);
    fs::write(fixture.root.join("f"), "ours\n").unwrap();
    fixture.commit_all("ours");
    assert!(!fixture.git_output(&["merge", "other"]).status.success());
    let conflicted = fs::read(fixture.root.join("f")).unwrap();
    let repo = fixture.open(&fixture.root);
    let store = ParkStore::open(&app_support(&fixture), &repo).unwrap();
    assert!(matches!(
        store.save("conflict", paths(&["f"])),
        Err(tempest_git::GitError::UnresolvedConflicts { paths }) if paths == [PathBuf::from("f")]
    ));
    assert!(store.list().unwrap().is_empty());
    assert_eq!(fs::read(fixture.root.join("f")).unwrap(), conflicted);
    assert!(fixture.root.join(".git/MERGE_HEAD").exists());
}

#[test]
fn refuses_a_path_outside_the_worktree() {
    let fixture = fixture();
    fs::write(fixture.root.join("f"), "changed\n").unwrap();
    let repo = fixture.open(&fixture.root);
    let store = ParkStore::open(&app_support(&fixture), &repo).unwrap();
    // An empty path would otherwise select every change in the worktree.
    for path in ["", "../f", "/etc/hosts", "./f"] {
        let result = store.save("escape", paths(&[path]));
        assert!(
            matches!(&result, Err(tempest_git::GitError::Park(message)) if message.contains("worktree-relative")),
            "{path:?}: {result:?}"
        );
    }
    assert!(store.list().unwrap().is_empty());
    assert_eq!(fs::read(fixture.root.join("f")).unwrap(), b"changed\n");
}

#[test]
fn parks_a_final_hunk_without_a_trailing_newline_and_restores_it() {
    let fixture = fixture();
    let file = fixture.root.join("f");
    let text = (1..=30).map(|n| format!("line {n}\n")).collect::<String>() + "end";
    fs::write(&file, &text).unwrap();
    fixture.commit_all("no trailing newline");
    let modified = text
        .replace("line 3\n", "changed 3\n")
        .replace("end", "new end");
    fs::write(&file, &modified).unwrap();
    let repo = fixture.open(&fixture.root);
    let store = ParkStore::open(&app_support(&fixture), &repo).unwrap();
    let entry = store
        .save(
            "eof",
            ParkSelection::Hunks {
                file: "f".into(),
                hunks: vec![1],
            },
        )
        .unwrap();
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        text.replace("line 3\n", "changed 3\n")
    );
    assert!(matches!(
        store.restore(&entry.id, true),
        RestoreOutcome::Clean
    ));
    assert_eq!(fs::read_to_string(&file).unwrap(), modified);
    assert!(store.list().unwrap().is_empty());
}
