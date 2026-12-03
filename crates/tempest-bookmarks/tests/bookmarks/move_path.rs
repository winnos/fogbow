use super::*;
use tempest_bookmarks::{AnchorState, Mnemonic};
use tempest_text::{Buffer, Change, SelectionSet, Transaction};

#[test]
fn move_path_preserves_a_file_bookmark_and_a_mnemonic_line() {
    let project = Project::new();
    let mut store = project.open();
    let text = "before\nmarked\nafter\n";
    store.add(file("old.txt")).unwrap();
    let list = store.create_list("Review").unwrap();
    store.set_default_list(list).unwrap();
    store
        .add(NewBookmark {
            mnemonic: Mnemonic::new('A'),
            description: "Review this line",
            ..line("old.txt", 1, text)
        })
        .unwrap();
    let mut expected = store.bookmarks().to_vec();
    for bookmark in &mut expected {
        bookmark.path = "new.txt".into();
    }
    std::fs::write(project.root.join("old.txt"), text).unwrap();
    std::fs::rename(project.root.join("old.txt"), project.root.join("new.txt")).unwrap();
    store
        .move_path(&project.root.join("old.txt"), Path::new("new.txt"))
        .unwrap();
    assert_eq!(store.bookmarks(), expected);
    assert_eq!(project.open().bookmarks(), expected);
}

#[test]
fn move_path_rekeys_descendants_by_component() {
    let project = Project::new();
    let mut store = project.open();
    for path in ["src/a.txt", "src/nested/b.txt", "src-other/c.txt"] {
        store.add(file(path)).unwrap();
    }
    store
        .move_path(Path::new("src"), Path::new("dest"))
        .unwrap();
    let reopened = project.open();
    let paths: Vec<_> = reopened
        .bookmarks()
        .iter()
        .map(|bookmark| bookmark.path.as_path())
        .collect();
    assert_eq!(
        paths,
        ["dest/a.txt", "dest/nested/b.txt", "src-other/c.txt"].map(Path::new)
    );
}

#[test]
fn move_path_without_a_match_skips_the_write() {
    let project = Project::new();
    let mut store = project.open();
    store.add(file("keep.txt")).unwrap();
    let snapshot = project.store_file();
    let previous = std::fs::metadata(&snapshot).unwrap();
    store
        .move_path(Path::new("missing.txt"), Path::new("other.txt"))
        .unwrap();
    assert_eq!(
        std::fs::metadata(snapshot).unwrap().modified().unwrap(),
        previous.modified().unwrap()
    );
    assert_eq!(project.open().bookmarks()[0].path, Path::new("keep.txt"));
}

#[test]
fn move_path_keeps_live_columns_for_edits_after_rename() {
    let project = Project::new();
    let mut store = project.open();
    store.add(line("old.txt", 1, "a\nb")).unwrap();
    let mut buffer = Buffer::new("a\nb");
    let mut selections = SelectionSet::default();
    let mut edit = |change| {
        Transaction::new(vec![change], selections.clone(), selections.clone())
            .apply(&mut buffer, &mut selections)
            .unwrap()
            .edits
    };
    store.apply_edits(Path::new("old.txt"), &edit(Change::new(3..3, "c")));
    store
        .move_path(Path::new("old.txt"), Path::new("new.txt"))
        .unwrap();
    store.apply_edits(Path::new("new.txt"), &edit(Change::new(1..4, "")));
    assert_eq!(store.bookmarks()[0].state, AnchorState::Approximate);
}
