use super::{Project, file};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};
use tempest_bookmarks::{AnchorState, Mnemonic, Target};

fn install_v1(project: &Project) -> PathBuf {
    let root = project.root.canonicalize().unwrap();
    let hash = Sha256::digest(root.as_os_str().as_encoded_bytes());
    let directory = project.support.join("bookmarks/v1");
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join(format!("{hash:x}.json"));
    let encoded_root = serde_json::to_string(&root).unwrap();
    let fixture = include_str!("../../../../fixtures/bookmarks/v1.json");
    fs::write(&path, fixture.replace("\"__ROOT__\"", &encoded_root)).unwrap();
    path
}

#[test]
fn v1_snapshot_loads_with_its_meaning() {
    let project = Project::new();
    install_v1(&project);
    let mut store = project.open();
    let bookmarks = store.bookmarks();
    let expected = [
        (
            1,
            "app.ts",
            Target::File,
            Mnemonic::new('F'),
            "project entry",
            AnchorState::Exact,
        ),
        (3, "exact.ts", Target::Line(1), None, "", AnchorState::Exact),
        (
            4,
            "approx.ts",
            Target::Line(1),
            None,
            "",
            AnchorState::Approximate,
        ),
    ];
    assert_eq!(bookmarks.len(), expected.len());
    for (bookmark, (id, path, target, mnemonic, description, state)) in
        bookmarks.iter().zip(expected)
    {
        assert_eq!(serde_json::to_value(bookmark.id).unwrap(), id);
        assert_eq!(bookmark.path, Path::new(path));
        assert_eq!(bookmark.target, target);
        assert_eq!(bookmark.mnemonic, mnemonic);
        assert_eq!(bookmark.description, description);
        assert_eq!(bookmark.state, state);
    }

    for (path, text) in [
        ("exact.ts", "inserted\nabove\nexact target\nbelow"),
        ("approx.ts", "inserted\ntop\napproximate target\nbottom"),
    ] {
        let path = Path::new(path);
        store.reconcile(path, text).unwrap();
        let reconciled = store.in_file(path);
        assert_eq!(reconciled[0].target, Target::Line(2));
        assert_eq!(reconciled[0].state, AnchorState::Exact);
    }
    assert_eq!(
        serde_json::to_value(store.add(file("new.ts")).unwrap()).unwrap(),
        6
    );
}

fn v2_path(v1: &Path) -> PathBuf {
    v1.parent()
        .unwrap()
        .with_file_name("v2")
        .join(v1.file_name().unwrap())
}

#[test]
fn v1_bytes_survive_migration_and_mutation() {
    let project = Project::new();
    let v1 = install_v1(&project);
    let original = fs::read(&v1).unwrap();
    let mut store = project.open();
    assert_eq!(fs::read(&v1).unwrap(), original);
    store.add(file("new.ts")).unwrap();
    assert_eq!(fs::read(v1).unwrap(), original);
}

#[test]
fn reopening_keeps_v2_mutations_and_ignores_later_v1_changes() {
    let project = Project::new();
    let v1 = install_v1(&project);
    let mut store = project.open();
    store
        .set_description(store.bookmarks()[0].id, "new build")
        .unwrap();
    let mut older: serde_json::Value = serde_json::from_slice(&fs::read(&v1).unwrap()).unwrap();
    older["bookmarks"][0]["description"] = "old build".into();
    fs::write(v1, serde_json::to_vec(&older).unwrap()).unwrap();
    assert_eq!(project.open().bookmarks()[0].description, "new build");
}

#[test]
fn existing_v2_wins_over_v1() {
    let project = Project::new();
    let id = project.open().add(file("existing.ts")).unwrap();
    install_v1(&project);
    let store = project.open();
    assert_eq!(store.bookmarks().len(), 1);
    assert_eq!(store.bookmarks()[0].id, id);
    assert_eq!(store.bookmarks()[0].path, Path::new("existing.ts"));
}

#[test]
fn corrupt_v1_stays_untouched() {
    let project = Project::new();
    let v1 = install_v1(&project);
    fs::write(&v1, b"invalid v1").unwrap();
    assert!(project.open().bookmarks().is_empty());
    assert_eq!(fs::read(&v1).unwrap(), b"invalid v1");
    assert!(v1.parent().unwrap().read_dir().unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains(".corrupt-")
    }));
}

#[test]
fn fresh_support_directory_has_no_v1_storage() {
    let project = Project::new();
    project.open().add(file("fresh.ts")).unwrap();
    assert!(!project.support.join("bookmarks/v1").exists());
}

#[test]
fn invalid_v2_is_quarantined_and_replaced_from_v1() {
    let project = Project::new();
    let v1 = install_v1(&project);
    let expected = project.open().bookmarks().to_vec();
    let v2 = v2_path(&v1);
    let mut invalid: serde_json::Value = serde_json::from_slice(&fs::read(&v2).unwrap()).unwrap();
    invalid["sets"][0]["default_list"] = 999.into();
    let invalid = serde_json::to_vec(&invalid).unwrap();
    fs::write(&v2, &invalid).unwrap();

    assert_eq!(project.open().bookmarks(), expected);
    let quarantined: Vec<_> = v2
        .parent()
        .unwrap()
        .read_dir()
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .contains(".corrupt-")
        })
        .collect();
    assert_eq!(quarantined.len(), 1);
    assert_eq!(fs::read(&quarantined[0]).unwrap(), invalid);
    assert_eq!(project.open().bookmarks(), expected);
}

#[test]
fn mutation_remigrates_when_v2_disappears_after_open() {
    let project = Project::new();
    let v1 = install_v1(&project);
    let mut store = project.open();
    let expected = store.bookmarks().to_vec();
    fs::remove_file(v2_path(&v1)).unwrap();
    let added = store.add(file("new.ts")).unwrap();

    let reopened = project.open();
    assert_eq!(&reopened.bookmarks()[..expected.len()], expected);
    assert_eq!(reopened.bookmarks()[expected.len()].id, added);
    assert_eq!(serde_json::to_value(added).unwrap(), 6);
}

#[test]
fn concurrent_opens_migrate_once_and_see_identical_ids() {
    let project = Project::new();
    let v1 = install_v1(&project);
    let barrier = std::sync::Barrier::new(2);
    let (first, second) = std::thread::scope(|scope| {
        let first = scope.spawn(|| {
            barrier.wait();
            project.open()
        });
        barrier.wait();
        let second = project.open();
        (first.join().unwrap(), second)
    });
    assert!(!first.bookmarks().is_empty());
    assert_eq!(first.bookmarks(), second.bookmarks());
    // A second publication from v1 would erase this distinguishing v2 change.
    let v2 = v2_path(&v1);
    let mut bytes = fs::read(&v2).unwrap();
    bytes.push(b'\n');
    fs::write(&v2, &bytes).unwrap();
    assert_eq!(project.open().bookmarks(), second.bookmarks());
    assert_eq!(fs::read(v2).unwrap(), bytes);
}

#[test]
fn v1_bookmarks_land_in_the_default_list_of_the_base_set() {
    let project = Project::new();
    install_v1(&project);
    let store = project.open();
    let default = store.default_list();
    assert_eq!(store.lists().len(), 1);
    assert_eq!(store.lists()[0].id, default);
    assert_eq!(store.lists()[0].name, "Bookmarks");
    assert_eq!(store.in_list(default).len(), store.bookmarks().len());
    assert!(store.follow_branches());
    assert_eq!(store.active_branch(), None);
    let entry = store.by_mnemonic(Mnemonic::new('F').unwrap()).unwrap();
    assert_eq!(serde_json::to_value(entry.id).unwrap(), 1);
}

#[test]
fn unusable_v1_snapshots_are_ignored_without_quarantine_or_rewrite() {
    let project = Project::new();
    let v1 = install_v1(&project);
    let valid: serde_json::Value = serde_json::from_slice(&fs::read(&v1).unwrap()).unwrap();
    let mut other_root = valid.clone();
    other_root["root"] = serde_json::to_value(project.support.join("elsewhere")).unwrap();
    let mut other_version = valid;
    other_version["version"] = 2.into();
    for snapshot in [other_root, other_version] {
        let bytes = serde_json::to_vec(&snapshot).unwrap();
        fs::write(&v1, &bytes).unwrap();
        let v2 = v2_path(&v1);
        let _ = fs::remove_file(&v2);
        let mut store = project.open();
        assert!(store.bookmarks().is_empty());
        store.add(file("new.ts")).unwrap();
        assert_eq!(fs::read(&v1).unwrap(), bytes);
        assert!(v1.parent().unwrap().read_dir().unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains(".corrupt-")
        }));
    }
}
