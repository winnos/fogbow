use super::{Project, file};
use std::fs;
use tempest_bookmarks::{BookmarkError, ListId, Mnemonic, NewBookmark};

fn names(project: &Project) -> Vec<String> {
    project
        .open()
        .lists()
        .iter()
        .map(|list| list.name.clone())
        .collect()
}

#[test]
fn starts_with_a_default_bookmarks_list() {
    let project = Project::new();
    let mut store = project.open();
    let default = store.default_list();
    assert_eq!(store.lists().len(), 1);
    assert_eq!(store.lists()[0].id, default);
    assert_eq!(store.lists()[0].name, "Bookmarks");
    let id = store.add(file("main.ts")).unwrap();
    let bookmarks = store.in_list(default);
    assert_eq!(bookmarks.len(), 1);
    assert_eq!(bookmarks[0].id, id);
    assert_eq!(bookmarks[0].list, default);
}

#[test]
fn creation_appends_trimmed_names_with_persistent_fresh_ids() {
    let project = Project::new();
    let mut store = project.open();
    let deleted = store.create_list("  Scratch ").unwrap();
    assert_eq!(store.lists()[1].name, "Scratch");
    store.delete_list(deleted).unwrap();
    drop(store);

    let mut reopened = project.open();
    let first = reopened.create_list("  Work ").unwrap();
    let second = reopened.create_list("Later").unwrap();
    reopened.rename_list(second, " Next  ").unwrap();
    assert_ne!(first, deleted);
    assert_ne!(first, second);
    assert_eq!(names(&project), ["Bookmarks", "Work", "Next"]);
    assert_eq!(project.open().lists()[2].id, second);
}

#[test]
fn create_and_rename_validate_list_names() {
    let project = Project::new();
    let mut store = project.open();
    let work = store.create_list("Work").unwrap();
    for name in ["", " \t "] {
        assert!(matches!(
            store.create_list(name),
            Err(BookmarkError::InvalidListName)
        ));
        assert!(matches!(
            store.rename_list(work, name),
            Err(BookmarkError::InvalidListName)
        ));
    }
    assert!(matches!(
        store.create_list(" Work "),
        Err(BookmarkError::DuplicateListName)
    ));
    assert!(matches!(
        store.rename_list(work, " Bookmarks "),
        Err(BookmarkError::DuplicateListName)
    ));
    assert_eq!(names(&project), ["Bookmarks", "Work"]);
}

#[test]
fn changing_the_default_changes_where_new_bookmarks_go() {
    let project = Project::new();
    let mut store = project.open();
    let original = store.default_list();
    let work = store.create_list("Work").unwrap();
    let first = store.add(file("first.ts")).unwrap();
    store.set_default_list(work).unwrap();
    let second = store.add(file("second.ts")).unwrap();
    assert_eq!(project.open().default_list(), work);
    assert_eq!(store.in_list(original)[0].id, first);
    assert_eq!(store.in_list(work)[0].id, second);
    let conflict = store.add(file("first.ts"));
    assert!(matches!(conflict, Err(BookmarkError::Conflict { existing }) if existing == first));
    assert_eq!(
        store
            .add(NewBookmark {
                replace: true,
                ..file("first.ts")
            })
            .unwrap(),
        first
    );
    assert_eq!(store.in_list(original)[0].id, first);
}

#[test]
fn deleting_a_list_removes_its_bookmarks_and_frees_their_mnemonics() {
    let project = Project::new();
    let mut store = project.open();
    let default = store.default_list();
    let kept = store.add(file("kept.ts")).unwrap();
    let work = store.create_list("Work").unwrap();
    store.set_default_list(work).unwrap();
    let mnemonic = Mnemonic::new('W');
    store
        .add(NewBookmark {
            mnemonic,
            ..file("deleted.ts")
        })
        .unwrap();
    store.set_default_list(default).unwrap();
    store.delete_list(work).unwrap();
    let mut reopened = project.open();
    assert_eq!(reopened.bookmarks().len(), 1);
    assert_eq!(reopened.bookmarks()[0].id, kept);
    assert!(reopened.in_list(work).is_empty());
    reopened
        .add(NewBookmark {
            mnemonic,
            ..file("reused.ts")
        })
        .unwrap();
}

#[test]
fn deleting_the_default_is_refused_with_or_without_other_lists() {
    let project = Project::new();
    let mut store = project.open();
    let original = store.default_list();
    let work = store.create_list("Work").unwrap();
    for _ in 0..2 {
        let snapshot = fs::read(project.store_file()).unwrap();
        assert!(matches!(
            store.delete_list(original),
            Err(BookmarkError::DefaultList)
        ));
        assert_eq!(fs::read(project.store_file()).unwrap(), snapshot);
        if store.lists().len() > 1 {
            store.delete_list(work).unwrap();
        }
    }
}

#[test]
fn unknown_list_ids_are_refused_by_list_mutations() {
    let project = Project::new();
    let mut store = project.open();
    let unknown: ListId = serde_json::from_str("999").unwrap();
    assert!(matches!(
        store.rename_list(unknown, "Other"),
        Err(BookmarkError::UnknownList)
    ));
    assert!(matches!(
        store.set_default_list(unknown),
        Err(BookmarkError::UnknownList)
    ));
    assert!(matches!(
        store.delete_list(unknown),
        Err(BookmarkError::UnknownList)
    ));
}

#[test]
fn stale_stores_create_lists_with_distinct_ids() {
    let project = Project::new();
    let mut first = project.open();
    let mut second = project.open();
    let one = first.create_list("One").unwrap();
    let two = second.create_list("Two").unwrap();
    assert_ne!(one, two);
    assert_eq!(names(&project), ["Bookmarks", "One", "Two"]);
}
