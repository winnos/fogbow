use super::{Project, file, line};
use std::{fs, path::Path};
use tempest_bookmarks::{BookmarkError, BookmarkStore, Mnemonic, NewBookmark, Switch, Target};
use tempest_git::Head;
use tempest_text::{Buffer, Change, SelectionSet, Transaction};

const SOURCE: &str = "before\ntarget\nafter";

fn head(branch: &str) -> Head {
    Head {
        branch: Some(branch.into()),
        oid: Some("test-oid".into()),
    }
}

fn insert_unsaved_line(store: &mut BookmarkStore) {
    let mut buffer = Buffer::new(SOURCE);
    let mut selections = SelectionSet::default();
    let edit = Transaction::new(
        vec![Change::new(0..0, "inserted\n")],
        selections.clone(),
        selections.clone(),
    )
    .apply(&mut buffer, &mut selections)
    .unwrap();
    store.apply_edits(Path::new("main.ts"), &edit.edits);
}

#[test]
fn first_named_branch_forks_the_base_with_fresh_bookmark_ids() {
    let project = Project::new();
    let mut store = project.open();
    let list = store.create_list("Work").unwrap();
    store.set_default_list(list).unwrap();
    let base = store.add(file("base.ts")).unwrap();
    assert_eq!(store.active_branch(), None);

    assert_eq!(store.follow_head(&head("main")).unwrap(), Switch::Forked);
    assert_eq!(store.active_branch(), Some("main"));
    assert_eq!(store.default_list(), list);
    let fork = store.in_list(list)[0];
    assert_eq!(fork.path, Path::new("base.ts"));
    assert_ne!(fork.id, base);
    let snapshot: serde_json::Value =
        serde_json::from_slice(&fs::read(project.store_file()).unwrap()).unwrap();
    assert!(snapshot["sets"][0]["branch"].is_null());
    assert_eq!(
        snapshot["sets"][0]["bookmarks"][0]["id"],
        serde_json::to_value(base).unwrap()
    );
}

#[test]
fn branches_diverge_and_restore_their_own_bookmarks_and_ids() {
    let project = Project::new();
    let mut store = project.open();
    let main = head("main");
    let feature = head("feature");
    store.follow_head(&main).unwrap();
    let id = store.add(file("main.ts")).unwrap();
    assert_eq!(store.follow_head(&feature).unwrap(), Switch::Forked);
    let fork = store.bookmarks()[0].id;
    assert_ne!(id, fork);
    store.set_description(fork, "feature-only").unwrap();
    let extra = store.add(file("extra.ts")).unwrap();

    assert_eq!(store.follow_head(&main).unwrap(), Switch::Restored);
    assert_eq!(store.bookmarks().len(), 1);
    assert_eq!(store.bookmarks()[0].id, id);
    assert_eq!(store.bookmarks()[0].description, "");
    assert_eq!(store.follow_head(&feature).unwrap(), Switch::Restored);
    assert_eq!(store.bookmarks()[0].id, fork);
    assert_eq!(store.bookmarks()[0].description, "feature-only");
    assert_eq!(store.bookmarks()[1].id, extra);
}

#[test]
fn repeated_detached_and_disabled_reports_do_not_write() {
    let project = Project::new();
    let mut store = project.open();
    assert!(store.follow_branches());
    let main = head("main");
    store.follow_head(&main).unwrap();
    let path = project.store_file();
    let mut bytes = fs::read(&path).unwrap();
    bytes.push(b'\n'); // Even a same-content rewrite would change this snapshot.
    fs::write(&path, &bytes).unwrap();
    for report in [
        main,
        Head {
            branch: None,
            oid: Some("detached".into()),
        },
    ] {
        assert_eq!(store.follow_head(&report).unwrap(), Switch::Unchanged);
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
    store.set_follow_branches(false).unwrap();
    let mut bytes = fs::read(&path).unwrap();
    bytes.push(b'\n');
    fs::write(&path, &bytes).unwrap();
    assert_eq!(
        store.follow_head(&head("feature")).unwrap(),
        Switch::Unchanged
    );
    assert_eq!(fs::read(path).unwrap(), bytes);
}

#[test]
fn an_unborn_branch_keeps_its_set_after_its_first_commit() {
    let project = Project::new();
    let mut store = project.open();
    let mut main = head("main");
    main.oid = None;
    assert_eq!(store.follow_head(&main).unwrap(), Switch::Forked);
    let id = store.add(file("main.ts")).unwrap();
    assert_eq!(store.follow_head(&head("main")).unwrap(), Switch::Unchanged);
    assert_eq!(store.active_branch(), Some("main"));
    assert_eq!(store.bookmarks()[0].id, id);
}

#[test]
fn disabling_follow_persists_and_freezes_the_active_set_until_reenabled() {
    let project = Project::new();
    let mut store = project.open();
    store.follow_head(&head("main")).unwrap();
    let id = store.add(file("main.ts")).unwrap();
    store.set_follow_branches(false).unwrap();
    let mut store = project.open();
    assert!(!store.follow_branches());
    assert_eq!(store.active_branch(), Some("main"));
    assert_eq!(store.bookmarks()[0].id, id);
    assert_eq!(
        store.follow_head(&head("feature")).unwrap(),
        Switch::Unchanged
    );
    assert_eq!(store.bookmarks()[0].id, id);
    store.set_follow_branches(true).unwrap();
    assert!(project.open().follow_branches());
    assert_eq!(store.follow_head(&head("feature")).unwrap(), Switch::Forked);
    assert_eq!(store.active_branch(), Some("feature"));
}

#[test]
fn forks_preserve_anchors_mnemonics_default_and_order() {
    let project = Project::new();
    let mut store = project.open();
    store.follow_head(&head("main")).unwrap();
    let work = store.create_list("Work").unwrap();
    store.set_default_list(work).unwrap();
    let mnemonic = Mnemonic::new('T').unwrap();
    store.add(file("first.ts")).unwrap();
    let original = store
        .add(NewBookmark {
            mnemonic: Some(mnemonic),
            description: "target",
            ..line("main.ts", 1, SOURCE)
        })
        .unwrap();
    assert_eq!(store.follow_head(&head("feature")).unwrap(), Switch::Forked);
    assert_eq!(store.default_list(), work);
    assert_eq!(
        store
            .in_list(work)
            .iter()
            .map(|bookmark| bookmark.path.as_path())
            .collect::<Vec<_>>(),
        [Path::new("first.ts"), Path::new("main.ts")]
    );
    let path = Path::new("main.ts");
    store
        .reconcile(path, &format!("inserted\n{SOURCE}"))
        .unwrap();
    let placed = store.by_mnemonic(mnemonic).unwrap();
    assert_ne!(placed.id, original);
    assert_eq!(placed.target, Target::Line(2));
    assert_eq!(placed.description, "target");
}

#[test]
fn unsaved_rows_do_not_leak_into_forked_or_restored_sets() {
    let project = Project::new();
    let mut store = project.open();
    let main = head("main");
    store.follow_head(&main).unwrap();
    let id = store.add(line("main.ts", 1, SOURCE)).unwrap();
    insert_unsaved_line(&mut store);
    assert_eq!(store.bookmarks()[0].target, Target::Line(2));
    assert_eq!(store.follow_head(&head("feature")).unwrap(), Switch::Forked);
    assert_eq!(store.bookmarks()[0].target, Target::Line(1));
    assert_eq!(store.follow_head(&main).unwrap(), Switch::Restored);
    assert_eq!(store.bookmarks()[0].id, id);
    assert_eq!(store.bookmarks()[0].target, Target::Line(1));
}

#[test]
fn a_stale_store_adopts_the_persisted_set_before_mutating() {
    let project = Project::new();
    let mut first = project.open();
    first.follow_head(&head("main")).unwrap();
    let old = first.add(line("main.ts", 1, SOURCE)).unwrap();
    insert_unsaved_line(&mut first);
    let mut second = project.open();
    second.follow_head(&head("feature")).unwrap();
    let fork = second.bookmarks()[0].id;

    assert!(matches!(
        first.remove(old),
        Err(BookmarkError::ActiveSetChanged)
    ));
    assert_eq!(first.active_branch(), Some("feature"));
    assert_eq!(first.bookmarks()[0].target, Target::Line(1));
    first.set_description(fork, "new active set").unwrap();
    assert_eq!(project.open().bookmarks()[0].description, "new active set");
    first.follow_head(&head("main")).unwrap();
    assert_eq!(first.bookmarks()[0].id, old);
    assert_eq!(first.bookmarks()[0].description, "");
}

#[test]
fn active_branch_and_its_bookmarks_survive_reopen() {
    let project = Project::new();
    let mut store = project.open();
    store.follow_head(&head("main")).unwrap();
    store.follow_head(&head("feature/topic")).unwrap();
    let id = store.add(file("feature.ts")).unwrap();
    drop(store);
    let reopened = project.open();
    assert_eq!(reopened.active_branch(), Some("feature/topic"));
    assert_eq!(reopened.bookmarks()[0].id, id);
}

#[test]
fn deleting_a_list_on_one_branch_keeps_that_list_on_another() {
    let project = Project::new();
    let mut store = project.open();
    let main = head("main");
    store.follow_head(&main).unwrap();
    let work = store.create_list("Work").unwrap();
    let id = store.add(file("main.ts")).unwrap();
    store.move_to_list(id, work, None).unwrap();
    assert_eq!(store.follow_head(&head("feature")).unwrap(), Switch::Forked);
    store.delete_list(work).unwrap();
    assert!(store.bookmarks().is_empty());
    assert_eq!(store.lists().len(), 1);

    assert_eq!(store.follow_head(&main).unwrap(), Switch::Restored);
    assert_eq!(store.lists()[1].id, work);
    assert_eq!(store.in_list(work)[0].id, id);
    assert_eq!(project.open().in_list(work)[0].id, id);
}

#[test]
fn detached_head_before_any_named_branch_keeps_the_base_set() {
    let project = Project::new();
    let mut store = project.open();
    let base = store.add(file("base.ts")).unwrap();
    let detached = Head {
        branch: None,
        oid: Some("detached".into()),
    };
    assert_eq!(store.follow_head(&detached).unwrap(), Switch::Unchanged);
    assert_eq!(store.active_branch(), None);
    assert_eq!(store.bookmarks()[0].id, base);
    let added = store.add(file("detached.ts")).unwrap();
    assert_eq!(project.open().bookmarks()[1].id, added);

    assert_eq!(store.follow_head(&head("main")).unwrap(), Switch::Forked);
    assert_eq!(store.bookmarks().len(), 2);
}

#[test]
fn reenabling_follow_restores_a_saved_branch_set() {
    let project = Project::new();
    let mut store = project.open();
    let main = head("main");
    let feature = head("feature");
    store.follow_head(&main).unwrap();
    store.follow_head(&feature).unwrap();
    let feature_id = store.add(file("feature.ts")).unwrap();
    store.follow_head(&main).unwrap();
    store.set_follow_branches(false).unwrap();
    assert_eq!(store.follow_head(&feature).unwrap(), Switch::Unchanged);
    assert_eq!(store.active_branch(), Some("main"));
    assert!(store.in_file(Path::new("feature.ts")).is_empty());

    store.set_follow_branches(true).unwrap();
    assert_eq!(store.follow_head(&feature).unwrap(), Switch::Restored);
    assert_eq!(store.in_file(Path::new("feature.ts"))[0].id, feature_id);
}

#[test]
fn stale_handle_cannot_delete_a_list_from_the_persisted_branch() {
    let project = Project::new();
    let mut stale = project.open();
    stale.follow_head(&head("main")).unwrap();
    let work = stale.create_list("Work").unwrap();
    stale.add(file("kept.ts")).unwrap();
    let mut current = project.open();
    current.follow_head(&head("feature")).unwrap();

    assert!(matches!(
        stale.delete_list(work),
        Err(BookmarkError::ActiveSetChanged)
    ));
    assert_eq!(project.open().lists()[1].id, work);
    assert_eq!(stale.active_branch(), Some("feature"));
}

#[test]
fn stale_handle_cannot_add_to_the_persisted_branch_until_retry() {
    let project = Project::new();
    let mut stale = project.open();
    stale.follow_head(&head("main")).unwrap();
    let mut current = project.open();
    current.follow_head(&head("feature")).unwrap();

    assert!(matches!(
        stale.add(file("new.ts")),
        Err(BookmarkError::ActiveSetChanged)
    ));
    assert!(project.open().bookmarks().is_empty());
    assert_eq!(stale.active_branch(), Some("feature"));
    let added = stale.add(file("new.ts")).unwrap();
    assert_eq!(project.open().bookmarks()[0].id, added);
}

#[test]
fn stale_handle_reports_a_restored_set_when_following_the_persisted_head() {
    let project = Project::new();
    let mut stale = project.open();
    stale.follow_head(&head("main")).unwrap();
    stale.add(line("main.ts", 1, SOURCE)).unwrap();
    insert_unsaved_line(&mut stale);
    let mut current = project.open();
    let feature = head("feature");
    current.follow_head(&feature).unwrap();

    assert_eq!(stale.follow_head(&feature).unwrap(), Switch::Restored);
    assert_eq!(stale.active_branch(), Some("feature"));
    assert_eq!(stale.bookmarks()[0].target, Target::Line(1));
    assert_eq!(stale.bookmarks()[0].id, current.bookmarks()[0].id);
    assert_eq!(stale.follow_head(&feature).unwrap(), Switch::Unchanged);
}
