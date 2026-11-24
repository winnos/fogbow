use super::{Project, file, line};
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::os::unix::fs::{PermissionsExt, symlink};
use std::{fs, path::Path};
use tempest_bookmarks::{AnchorState, BookmarkError, BookmarkStore, Mnemonic, NewBookmark, Target};

#[test]
fn line_and_file_bookmarks_survive_a_reopen() {
    let project = Project::new();
    let mut store = project.open();
    let line_id = store
        .add(NewBookmark {
            mnemonic: Mnemonic::new('a'),
            description: "entry point",
            ..line("main.ts", 1, "one\ntwo\nthree")
        })
        .unwrap();
    let file_id = store.add(file("main.ts")).unwrap();
    let expected = store.bookmarks().to_vec();
    drop(store);

    let reopened = project.open();
    assert_eq!(reopened.bookmarks(), expected);
    let items = reopened.in_file(Path::new("main.ts"));
    assert_eq!(
        (items[0].id, items[0].target, items[0].state),
        (line_id, Target::Line(1), AnchorState::Exact)
    );
    assert_eq!((items[1].id, items[1].target), (file_id, Target::File));
    assert!(project.store_file().is_file());
}

#[test]
fn store_file_is_named_by_the_root_hash_under_bookmarks_v2() {
    let project = Project::new();
    #[cfg(unix)]
    let mut store = {
        let alias = project.root.with_file_name("project-link");
        symlink(&project.root, &alias).unwrap();
        BookmarkStore::open(&project.support, &alias).unwrap()
    };
    #[cfg(not(unix))]
    let mut store = project.open();
    store.add(file("main.ts")).unwrap();

    let root = project.root.canonicalize().unwrap();
    let hash = format!("{:x}", Sha256::digest(root.as_os_str().as_encoded_bytes()));
    let version_dir = project.support.join("bookmarks/v2");
    assert_eq!(
        project.store_file(),
        version_dir.join(format!("{hash}.json"))
    );
    assert!(version_dir.join(format!("{hash}.lock")).is_file());
    assert_eq!(hash.len(), 64);
    let snapshot: serde_json::Value =
        serde_json::from_slice(&fs::read(project.store_file()).unwrap()).unwrap();
    assert_eq!(snapshot["version"], 2);
    let sets = snapshot["sets"].as_array().unwrap();
    assert_eq!(sets.len(), 1);
    assert!(sets[0]["branch"].is_null());
    for bookmark in sets[0]["bookmarks"].as_array().unwrap() {
        assert_eq!(bookmark["list"], sets[0]["default_list"]);
    }
    assert_eq!(snapshot["root"], root.to_str().unwrap());
}

#[test]
fn bookmarks_directory_can_be_created_and_reopened() {
    let project = Project::new();
    assert!(!project.support.exists());
    assert!(project.open().bookmarks().is_empty());
    assert!(project.support.join("bookmarks/v2").is_dir());
    assert!(project.open().bookmarks().is_empty());
}

#[cfg(unix)]
#[test]
fn bookmarks_directory_is_private_to_the_user() {
    let project = Project::new();
    project.open();
    let permissions = fs::metadata(project.support.join("bookmarks"))
        .unwrap()
        .permissions();
    assert_eq!(permissions.mode() & 0o777, 0o700);
}

#[test]
fn paths_are_stored_relative_to_the_root() {
    let project = Project::new();
    let mut store = project.open();
    let absolute = project.root.join("src/main.ts");
    store
        .add(NewBookmark {
            path: &absolute,
            ..file("unused")
        })
        .unwrap();
    assert_eq!(store.in_file(&absolute)[0].path, Path::new("src/main.ts"));
    let snapshot: serde_json::Value =
        serde_json::from_slice(&fs::read(project.store_file()).unwrap()).unwrap();
    assert_eq!(snapshot["sets"][0]["bookmarks"][0]["path"], "src/main.ts");
    assert_eq!(project.open().in_file(Path::new("src/main.ts")).len(), 1);
}

#[test]
fn path_outside_the_project_is_refused() {
    let project = Project::new();
    let mut store = project.open();
    let outside = project.root.with_file_name("outside");
    fs::create_dir(&outside).unwrap();
    #[cfg(unix)]
    {
        symlink(&outside, project.root.join("link")).unwrap();
        symlink(outside.join("missing"), project.root.join("dangling")).unwrap();
    }
    let absolute = outside.join("main.ts");
    for path in [
        absolute.as_path(),
        Path::new("../outside/main.ts"),
        #[cfg(unix)]
        Path::new("link/main.ts"),
        #[cfg(unix)]
        Path::new("dangling"),
    ] {
        assert!(matches!(
            store.add(NewBookmark {
                path,
                ..file("unused")
            }),
            Err(BookmarkError::OutsideProject)
        ));
    }
    assert!(store.bookmarks().is_empty());
}

#[test]
fn line_past_the_end_is_refused() {
    let project = Project::new();
    let mut store = project.open();
    assert!(matches!(
        store.add(line("main.ts", 2, "one\n")),
        Err(BookmarkError::LineOutOfRange)
    ));
    assert!(matches!(
        store.add(NewBookmark {
            target: Target::Line(0),
            ..file("main.ts")
        }),
        Err(BookmarkError::LineOutOfRange)
    ));
    assert!(store.add(line("main.ts", 1, "one\n")).is_ok());
    assert!(store.add(line("empty.ts", 0, "")).is_ok());
}

#[test]
fn corrupt_store_is_quarantined_and_starts_empty() {
    let project = Project::new();
    project.open().add(file("main.ts")).unwrap();
    let path = project.store_file();
    fs::write(&path, b"corrupt bytes").unwrap();
    let mut reopened = project.open();
    assert!(reopened.bookmarks().is_empty());
    assert!(!path.exists());
    let prefix = format!("{}.corrupt-", path.file_name().unwrap().to_str().unwrap());
    let quarantined = path
        .parent()
        .unwrap()
        .read_dir()
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with(&prefix)
        })
        .unwrap();
    assert_eq!(fs::read(quarantined).unwrap(), b"corrupt bytes");
    reopened.add(file("new.ts")).unwrap();
    assert_eq!(project.open().bookmarks()[0].path, Path::new("new.ts"));
}

#[test]
fn store_for_another_root_is_not_loaded() {
    let project = Project::new();
    project.open().add(file("main.ts")).unwrap();
    let path = project.store_file();
    let mut snapshot: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    snapshot["root"] = "/different-project".into();
    let mismatched = serde_json::to_vec(&snapshot).unwrap();
    fs::write(&path, &mismatched).unwrap();
    let mut reopened = project.open();
    assert!(reopened.bookmarks().is_empty());
    assert_eq!(fs::read(&path).unwrap(), mismatched);
    reopened.add(file("fresh.ts")).unwrap();
    assert_eq!(project.open().bookmarks(), reopened.bookmarks());
}

#[test]
fn two_projects_do_not_share_bookmarks() {
    let project = Project::new();
    let other = project.root.with_file_name("other");
    fs::create_dir(&other).unwrap();
    project.open().add(file("one.ts")).unwrap();
    let mut other_store = BookmarkStore::open(&project.support, &other).unwrap();
    assert!(other_store.bookmarks().is_empty());
    other_store.add(file("two.ts")).unwrap();
    assert_eq!(project.open().bookmarks()[0].path, Path::new("one.ts"));
    assert_eq!(
        BookmarkStore::open(&project.support, &other)
            .unwrap()
            .bookmarks()[0]
            .path,
        Path::new("two.ts")
    );
}

#[test]
fn description_can_be_changed_and_persists() {
    let project = Project::new();
    let mut store = project.open();
    let id = store.add(file("main.ts")).unwrap();
    store
        .set_description(id, "application entry point")
        .unwrap();
    assert_eq!(
        project.open().bookmarks()[0].description,
        "application entry point"
    );
}

#[test]
fn removing_a_bookmark_persists() {
    let project = Project::new();
    let mut store = project.open();
    let id = store.add(file("main.ts")).unwrap();
    let other = store.add(file("other.ts")).unwrap();
    store.remove(id).unwrap();
    assert!(matches!(
        store.remove(id),
        Err(BookmarkError::UnknownBookmark)
    ));
    assert_eq!(
        project
            .open()
            .bookmarks()
            .iter()
            .map(|bookmark| bookmark.id)
            .collect::<Vec<_>>(),
        [other]
    );
}

#[test]
fn stale_stores_keep_both_bookmarks_and_allocate_distinct_ids() {
    let project = Project::new();
    let mut first = project.open();
    let mut second = project.open();

    let a = first.add(file("a.ts")).unwrap();
    let b = second.add(file("b.ts")).unwrap();
    assert_ne!(a, b);
    first.set_description(b, "added by another store").unwrap();
    second.remove(a).unwrap();

    let reopened = project.open();
    assert_eq!(reopened.bookmarks().len(), 1);
    let bookmark = &reopened.bookmarks()[0];
    assert_eq!(bookmark.id, b);
    assert_eq!(bookmark.description, "added by another store");
}

#[test]
fn stale_store_checks_new_conflicts_before_writing() {
    let project = Project::new();
    let mut first = project.open();
    let mut second = project.open();
    let mnemonic = Mnemonic::new('A');
    let a = first
        .add(NewBookmark {
            mnemonic,
            ..file("a.ts")
        })
        .unwrap();
    for request in [
        file("a.ts"),
        NewBookmark {
            mnemonic,
            ..file("b.ts")
        },
    ] {
        assert!(matches!(
            second.add(request),
            Err(BookmarkError::Conflict { existing }) if existing == a
        ));
    }
}

#[test]
fn stale_store_reconcile_keeps_another_stores_bookmark() {
    let project = Project::new();
    let mut first = project.open();
    first.add(line("main.ts", 1, "a\nb")).unwrap();
    let other = project.open().add(file("other.ts")).unwrap();

    first.reconcile(Path::new("main.ts"), "b\na").unwrap();
    let reopened = project.open();
    assert_eq!(
        reopened.in_file(Path::new("main.ts"))[0].target,
        Target::Line(0)
    );
    assert_eq!(reopened.in_file(Path::new("other.ts"))[0].id, other);
}
