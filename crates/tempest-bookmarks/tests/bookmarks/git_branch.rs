use super::{file, support::Fixture};
use std::path::Path;
use tempest_bookmarks::{BookmarkStore, Switch};

fn store(fixture: &Fixture) -> BookmarkStore {
    BookmarkStore::open(&fixture.support, &fixture.root).unwrap()
}

#[test]
fn real_branch_switches_restore_branch_specific_bookmarks() {
    let fixture = Fixture::new();
    std::fs::write(fixture.root.join("main.ts"), "export {};\n").unwrap();
    fixture.commit("first");
    let mut store = store(&fixture);
    store.add(file("main.ts")).unwrap();
    assert_eq!(store.follow_head(&fixture.head()).unwrap(), Switch::Forked);
    let main = store.bookmarks()[0].id;

    fixture.git(&["switch", "-c", "feature"]);
    assert_eq!(store.follow_head(&fixture.head()).unwrap(), Switch::Forked);
    let feature = store.bookmarks()[0].id;
    assert_ne!(main, feature);
    let added = store.add(file("feature.ts")).unwrap();

    fixture.git(&["switch", "main"]);
    assert_eq!(
        store.follow_head(&fixture.head()).unwrap(),
        Switch::Restored
    );
    assert_eq!(store.active_branch(), Some("main"));
    assert_eq!(store.bookmarks().len(), 1);
    assert_eq!(store.bookmarks()[0].id, main);

    fixture.git(&["switch", "feature"]);
    assert_eq!(
        store.follow_head(&fixture.head()).unwrap(),
        Switch::Restored
    );
    assert_eq!(store.active_branch(), Some("feature"));
    assert_eq!(store.bookmarks()[0].id, feature);
    assert_eq!(store.in_file(Path::new("feature.ts"))[0].id, added);
}

#[test]
fn detaching_head_preserves_the_active_set() {
    let fixture = Fixture::new();
    fixture.commit("first");
    let mut store = store(&fixture);
    store.follow_head(&fixture.head()).unwrap();
    let id = store.add(file("main.ts")).unwrap();

    fixture.git(&["switch", "--detach"]);
    let head = fixture.head();
    assert!(head.branch.is_none());
    assert!(head.oid.is_some());
    assert_eq!(store.follow_head(&head).unwrap(), Switch::Unchanged);
    assert_eq!(store.active_branch(), Some("main"));
    assert_eq!(store.bookmarks()[0].id, id);
}

#[test]
fn unborn_main_keeps_its_bookmarks_after_the_first_commit() {
    let fixture = Fixture::new();
    let mut store = store(&fixture);
    let unborn = fixture.head();
    assert_eq!(unborn.branch.as_deref(), Some("main"));
    assert!(unborn.oid.is_none());
    assert_eq!(store.follow_head(&unborn).unwrap(), Switch::Forked);
    let id = store.add(file("main.ts")).unwrap();
    fixture.commit("first");

    let committed = fixture.head();
    assert!(committed.oid.is_some());
    assert_eq!(store.follow_head(&committed).unwrap(), Switch::Unchanged);
    assert_eq!(store.bookmarks()[0].id, id);
}

#[test]
fn disabling_follow_ignores_real_branch_switches() {
    let fixture = Fixture::new();
    fixture.commit("first");
    let mut store = store(&fixture);
    store.follow_head(&fixture.head()).unwrap();
    let id = store.add(file("main.ts")).unwrap();
    store.set_follow_branches(false).unwrap();

    fixture.git(&["switch", "-c", "feature"]);
    let head = fixture.head();
    assert_eq!(head.branch.as_deref(), Some("feature"));
    assert_eq!(store.follow_head(&head).unwrap(), Switch::Unchanged);
    assert_eq!(store.active_branch(), Some("main"));
    assert_eq!(store.bookmarks()[0].id, id);
}

#[test]
fn a_repository_opened_on_a_detached_head_uses_the_base_set_until_a_branch() {
    let fixture = Fixture::new();
    fixture.commit("first");
    fixture.git(&["switch", "--detach"]);
    let mut store = store(&fixture);
    let base = store.add(file("base.ts")).unwrap();
    let head = fixture.head();
    assert!(head.branch.is_none());
    assert_eq!(store.follow_head(&head).unwrap(), Switch::Unchanged);
    assert_eq!(store.active_branch(), None);
    assert_eq!(store.bookmarks()[0].id, base);

    fixture.git(&["switch", "main"]);
    assert_eq!(store.follow_head(&fixture.head()).unwrap(), Switch::Forked);
    assert_eq!(store.active_branch(), Some("main"));
    assert_eq!(store.bookmarks()[0].path, Path::new("base.ts"));
}
