use super::{Project, file, line};
use std::path::Path;
use tempest_bookmarks::{BookmarkError, Mnemonic, NewBookmark};

#[test]
fn mnemonic_accepts_digits_and_letters_only() {
    for ascii in '\0'..='\x7f' {
        assert_eq!(
            Mnemonic::new(ascii).is_some(),
            ascii.is_ascii_alphanumeric(),
            "{ascii:?}"
        );
    }
    for character in ['é', 'Ａ', '１', 'ı'] {
        assert_eq!(Mnemonic::new(character), None);
    }
}

#[test]
fn lowercase_mnemonic_folds_to_uppercase() {
    for letter in 'a'..='z' {
        assert_eq!(
            Mnemonic::new(letter).unwrap().get(),
            letter.to_ascii_uppercase()
        );
    }
}

#[test]
fn reusing_a_mnemonic_returns_conflict_with_the_holder() {
    let project = Project::new();
    let mut store = project.open();
    let mnemonic = Mnemonic::new('x');
    let first = store
        .add(NewBookmark {
            mnemonic,
            ..file("first.ts")
        })
        .unwrap();
    assert!(
        matches!(store.add(NewBookmark { mnemonic, ..file("second.ts") }), Err(BookmarkError::Conflict { existing }) if existing == first)
    );
    let second = store.add(file("second.ts")).unwrap();
    assert!(
        matches!(store.set_mnemonic(second, mnemonic, false), Err(BookmarkError::Conflict { existing }) if existing == first)
    );
    assert_eq!(store.by_mnemonic(mnemonic.unwrap()).unwrap().id, first);
    assert_eq!(store.bookmarks()[1].mnemonic, None);
}

#[test]
fn replace_moves_the_mnemonic_and_keeps_the_old_bookmark() {
    let project = Project::new();
    let mut store = project.open();
    let mnemonic = Mnemonic::new('0');
    let first = store
        .add(NewBookmark {
            mnemonic,
            description: "keep me",
            ..file("first.ts")
        })
        .unwrap();
    let second = store
        .add(NewBookmark {
            mnemonic,
            replace: true,
            ..file("second.ts")
        })
        .unwrap();
    assert_eq!(store.by_mnemonic(mnemonic.unwrap()).unwrap().id, second);
    assert_eq!(store.in_file(Path::new("first.ts"))[0].mnemonic, None);
    assert_eq!(
        store.in_file(Path::new("first.ts"))[0].description,
        "keep me"
    );
    store.set_mnemonic(first, mnemonic, true).unwrap();
    let reopened = project.open();
    assert_eq!(reopened.by_mnemonic(mnemonic.unwrap()).unwrap().id, first);
    assert_eq!(reopened.in_file(Path::new("second.ts"))[0].mnemonic, None);
    assert_eq!(reopened.bookmarks().len(), 2);
    store.set_mnemonic(first, None, false).unwrap();
    assert!(project.open().by_mnemonic(mnemonic.unwrap()).is_none());
}

#[test]
fn anonymous_bookmarks_never_conflict_on_mnemonic() {
    let project = Project::new();
    let mut store = project.open();
    store.add(file("main.ts")).unwrap();
    store.add(line("main.ts", 0, "one\ntwo")).unwrap();
    store.add(line("main.ts", 1, "one\ntwo")).unwrap();
    assert_eq!(store.bookmarks().len(), 3);
    assert!(
        store
            .bookmarks()
            .iter()
            .all(|bookmark| bookmark.mnemonic.is_none())
    );
}

#[test]
fn second_bookmark_on_the_same_line_conflicts() {
    let project = Project::new();
    let mut store = project.open();
    let existing_line = store.add(line("main.ts", 0, "one")).unwrap();
    let existing_file = store.add(file("main.ts")).unwrap();
    for (bookmark, id) in [
        (line("main.ts", 0, "one"), existing_line),
        (file("main.ts"), existing_file),
    ] {
        assert!(
            matches!(store.add(bookmark), Err(BookmarkError::Conflict { existing }) if existing == id)
        );
    }
    store
        .add(NewBookmark {
            description: "replacement",
            replace: true,
            ..line("main.ts", 0, "one")
        })
        .unwrap();
    let reopened = project.open();
    assert_eq!(reopened.bookmarks().len(), 2);
    assert_eq!(reopened.bookmarks()[0].description, "replacement");
}

#[test]
fn by_mnemonic_finds_the_bookmark_across_files() {
    let project = Project::new();
    let mut store = project.open();
    let first = store
        .add(NewBookmark {
            mnemonic: Mnemonic::new('1'),
            ..file("first.ts")
        })
        .unwrap();
    let second = store
        .add(NewBookmark {
            mnemonic: Mnemonic::new('B'),
            ..line("second.ts", 0, "one")
        })
        .unwrap();
    let reopened = project.open();
    assert_eq!(
        reopened
            .by_mnemonic(Mnemonic::new('1').unwrap())
            .unwrap()
            .id,
        first
    );
    assert_eq!(
        reopened
            .by_mnemonic(Mnemonic::new('b').unwrap())
            .unwrap()
            .id,
        second
    );
    assert!(reopened.by_mnemonic(Mnemonic::new('C').unwrap()).is_none());
}
