use super::{Project, file, line};
use std::{fs, path::Path};
use tempest_bookmarks::{
    BookmarkError, BookmarkId, BookmarkStore, ListId, Mnemonic, NewBookmark, Target,
};

fn ids(store: &BookmarkStore, list: ListId) -> Vec<BookmarkId> {
    store
        .in_list(list)
        .into_iter()
        .map(|bookmark| bookmark.id)
        .collect()
}

#[test]
fn move_uses_the_target_lists_index_and_appends_when_past_the_end() {
    let project = Project::new();
    let mut store = project.open();
    let source = store.default_list();
    let a = store.add(file("a.ts")).unwrap();
    let b = store.add(file("b.ts")).unwrap();
    let c = store.add(file("c.ts")).unwrap();
    let d = store.add(file("d.ts")).unwrap();
    let target = store.create_list("Target").unwrap();
    store.set_default_list(target).unwrap();
    let first = store.add(file("first.ts")).unwrap();

    store.move_to_list(a, target, None).unwrap();
    assert_eq!(ids(&store, target), [first, a]);
    store.move_to_list(b, target, Some(1)).unwrap();
    assert_eq!(ids(&store, target), [first, b, a]);
    store.move_to_list(c, target, Some(usize::MAX)).unwrap();
    assert_eq!(ids(&store, target), [first, b, a, c]);
    assert_eq!(ids(&store, source), [d]);
}

#[test]
fn moving_preserves_identity_metadata_and_the_saved_anchor() {
    let project = Project::new();
    let mut store = project.open();
    let dest = store.create_list("Destination").unwrap();
    let mnemonic = Mnemonic::new('L');
    let id = store
        .add(NewBookmark {
            mnemonic,
            description: "a line",
            ..line("main.ts", 1, "above\ntarget\nbelow")
        })
        .unwrap();
    let mut expected = store.bookmarks()[0].clone();
    expected.list = dest;
    store.move_to_list(id, dest, None).unwrap();
    let mut reopened = project.open();
    assert_eq!(reopened.in_list(dest), [&expected]);
    reopened
        .reconcile(Path::new("main.ts"), "inserted\nabove\ntarget\nbelow")
        .unwrap();
    assert_eq!(reopened.in_list(dest)[0].target, Target::Line(2));
}

#[test]
fn neighbours_are_in_the_same_list_and_end_moves_do_not_write() {
    let project = Project::new();
    let mut store = project.open();
    let main = store.default_list();
    let other = store.create_list("Other").unwrap();
    let a = store.add(file("a.ts")).unwrap();
    store.set_default_list(other).unwrap();
    let between = store.add(file("between.ts")).unwrap();
    store.set_default_list(main).unwrap();
    let b = store.add(file("b.ts")).unwrap();
    store.move_up(b).unwrap();
    assert_eq!(ids(&store, main), [b, a]);
    assert_eq!(store.bookmarks()[1].id, between);
    store.move_down(b).unwrap();
    assert_eq!(ids(&store, main), [a, b]);

    let path = project.store_file();
    let mut bytes = fs::read(&path).unwrap();
    bytes.push(b'\n');
    fs::write(&path, &bytes).unwrap();
    store.move_up(a).unwrap();
    store.move_down(b).unwrap();
    assert_eq!(fs::read(path).unwrap(), bytes);
}

#[test]
fn moves_reject_unknown_bookmarks_and_lists() {
    let project = Project::new();
    let mut store = project.open();
    let missing = store.add(file("removed.ts")).unwrap();
    store.remove(missing).unwrap();
    let list = store.default_list();
    assert!(matches!(
        store.move_to_list(missing, list, None),
        Err(BookmarkError::UnknownBookmark)
    ));
    assert!(matches!(
        store.move_up(missing),
        Err(BookmarkError::UnknownBookmark)
    ));
    assert!(matches!(
        store.move_down(missing),
        Err(BookmarkError::UnknownBookmark)
    ));
    let id = store.add(file("main.ts")).unwrap();
    let deleted = store.create_list("Removed").unwrap();
    store.delete_list(deleted).unwrap();
    assert!(matches!(
        store.move_to_list(id, deleted, None),
        Err(BookmarkError::UnknownList)
    ));
}

#[test]
fn list_order_survives_a_reopen() {
    let project = Project::new();
    let mut store = project.open();
    let source = store.default_list();
    let a = store.add(file("a.ts")).unwrap();
    let b = store.add(file("b.ts")).unwrap();
    let c = store.add(file("c.ts")).unwrap();
    let dest = store.create_list("Destination").unwrap();
    store.move_to_list(b, dest, Some(0)).unwrap();
    store.move_down(a).unwrap();
    let reopened = project.open();
    assert_eq!(ids(&reopened, source), [c, a]);
    assert_eq!(ids(&reopened, dest), [b]);
}

#[test]
fn same_list_move_counts_from_the_removal_and_skips_unchanged_positions() {
    let project = Project::new();
    let mut store = project.open();
    let list = store.default_list();
    let a = store.add(file("a.ts")).unwrap();
    let b = store.add(file("b.ts")).unwrap();
    let c = store.add(file("c.ts")).unwrap();
    store.move_to_list(a, list, Some(2)).unwrap();
    assert_eq!(ids(&store, list), [b, c, a]);
    assert_eq!(ids(&project.open(), list), [b, c, a]);
    store.move_to_list(a, list, Some(1)).unwrap();
    assert_eq!(ids(&store, list), [b, a, c]);

    let path = project.store_file();
    let mut bytes = fs::read(&path).unwrap();
    bytes.push(b'\n');
    fs::write(&path, &bytes).unwrap();
    store.move_to_list(a, list, Some(1)).unwrap();
    store.move_to_list(c, list, Some(usize::MAX)).unwrap();
    assert_eq!(ids(&store, list), [b, a, c]);
    assert_eq!(fs::read(path).unwrap(), bytes);
}
