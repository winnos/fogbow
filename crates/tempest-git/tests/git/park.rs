use std::{
    ffi::OsStr,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use tempest_git::{ParkFileStatus, ParkSelection, ParkStore};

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
fn parks_modified_and_untracked_files_and_cleans_the_worktree() {
    let fixture = fixture();
    fs::write(fixture.root.join("f"), "staged\n").unwrap();
    fixture.git(&["add", "f"]);
    fs::write(fixture.root.join("f"), "park this\n").unwrap();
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
    assert_eq!(store.list().unwrap(), [entry.clone()]);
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
