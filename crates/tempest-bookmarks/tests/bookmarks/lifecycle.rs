use super::{Project, file};
use tempest_bookmarks::{Mnemonic, NewBookmark};

#[test]
fn removing_the_holder_frees_its_mnemonic() {
    let project = Project::new();
    let mut store = project.open();
    let mnemonic = Mnemonic::new('Q');
    let first = store
        .add(NewBookmark {
            mnemonic,
            ..file("first.ts")
        })
        .unwrap();
    store.remove(first).unwrap();
    let second = store
        .add(NewBookmark {
            mnemonic,
            ..file("second.ts")
        })
        .unwrap();
    assert_eq!(
        project.open().by_mnemonic(mnemonic.unwrap()).unwrap().id,
        second
    );
}

#[test]
fn removed_ids_are_not_reused_after_a_reopen() {
    let project = Project::new();
    let mut store = project.open();
    store.add(file("a.ts")).unwrap();
    let removed = store.add(file("b.ts")).unwrap();
    store.remove(removed).unwrap();
    drop(store);

    let mut reopened = project.open();
    let added = reopened.add(file("c.ts")).unwrap();
    assert_ne!(added, removed);
    assert_eq!(reopened.bookmarks().len(), 2);
}
