use crate::support::Sandbox;
use std::{
    fs, io,
    os::unix::fs::{PermissionsExt, symlink},
    sync::Barrier,
    thread,
};
use tempest_history::{HistoryError, HistoryStore, Retention};

#[test]
fn records_and_reads_revisions_after_reopen_and_file_deletion() {
    let sandbox = Sandbox::new();
    let path = sandbox.project.join("file.txt");
    let store = sandbox.open(Retention::default());
    fs::write(&path, b"first").unwrap();
    let first = store.record(&path, b"first").unwrap().unwrap();
    fs::write(&path, b"second").unwrap();
    let second = store.record(&path, b"second").unwrap().unwrap();
    assert!(first.id < second.id);
    assert_eq!(second.len, 6);
    fs::remove_file(&path).unwrap();
    drop(store);

    let reopened = sandbox.open(Retention::default());
    assert_eq!(reopened.revisions(&path).unwrap(), [second, first]);
    assert_eq!(reopened.content(&path, first.id).unwrap(), b"first");
    assert_eq!(reopened.content(&path, second.id).unwrap(), b"second");
}

#[test]
fn shares_blobs_across_files_and_skips_unchanged_revisions() {
    let sandbox = Sandbox::new();
    let store = sandbox.open(Retention::default());
    let first = sandbox.project.join("first.txt");
    let second = sandbox.project.join("second.txt");
    let a = store.record(&first, b"shared").unwrap().unwrap();
    assert_eq!(store.record(&first, b"shared").unwrap(), None);
    let b = store.record(&second, b"shared").unwrap().unwrap();
    assert!(b.id > a.id);
    assert_eq!(sandbox.objects().len(), 1);
    assert_eq!(store.revisions(&first).unwrap(), [a]);
    assert_eq!(store.revisions(&second).unwrap(), [b]);
    assert_eq!(store.content(&second, b.id).unwrap(), b"shared");
}

#[test]
fn paths_through_a_symlink_to_the_parent_share_an_index() {
    let sandbox = Sandbox::new();
    let store = sandbox.open(Retention::default());
    let alias = sandbox.project.join("alias");
    symlink(&sandbox.project, &alias).unwrap();
    let recorded = store
        .record(&alias.join("file.txt"), b"saved")
        .unwrap()
        .unwrap();

    assert_eq!(
        store.revisions(&sandbox.project.join("file.txt")).unwrap(),
        [recorded]
    );
    assert_eq!(sandbox.indexes().len(), 1);
}

#[test]
fn skips_large_files_and_keeps_the_store_private_and_outside_the_project() {
    let sandbox = Sandbox::new();
    let store = sandbox.open(Retention::default());
    let path = sandbox.project.join("large.txt");
    assert_eq!(
        store.record(&path, &vec![b'a'; 9 * 1024 * 1024]).unwrap(),
        None
    );
    assert!(sandbox.indexes().is_empty());
    assert!(sandbox.objects().is_empty());
    store.record(&path, b"small").unwrap().unwrap();
    assert_eq!(fs::read_dir(&sandbox.project).unwrap().count(), 0);
    let permissions = fs::metadata(sandbox.app_support.join("local-history"))
        .unwrap()
        .permissions();
    assert_eq!(permissions.mode() & 0o777, 0o700);
}

#[test]
fn detects_and_repairs_tampered_blobs_even_for_an_unchanged_revision() {
    let sandbox = Sandbox::new();
    let store = sandbox.open(Retention::default());
    let path = sandbox.project.join("file.txt");
    let revision = store.record(&path, b"original").unwrap().unwrap();
    let blob = sandbox.objects().pop().unwrap();

    for damaged in [b"cut".as_slice(), b"modified".as_slice()] {
        fs::write(&blob, damaged).unwrap();
        assert!(matches!(
            store.content(&path, revision.id),
            Err(HistoryError::Corrupt(_))
        ));
        assert_eq!(store.record(&path, b"original").unwrap(), None);
        assert_eq!(fs::read(&blob).unwrap(), b"original");
    }
}

#[test]
fn concurrent_store_handles_preserve_both_revisions() {
    let sandbox = Sandbox::new();
    let path = sandbox.project.join("file.txt");
    let first = sandbox.open(Retention::default());
    let second = sandbox.open(Retention::default());
    let start = Barrier::new(2);
    let (a, b) = thread::scope(|scope| {
        let writer = scope.spawn(|| {
            start.wait();
            first.record(&path, b"first").unwrap().unwrap()
        });
        start.wait();
        let b = second.record(&path, b"second").unwrap().unwrap();
        (writer.join().unwrap(), b)
    });
    let revisions = first.revisions(&path).unwrap();
    assert_eq!(revisions.len(), 2);
    assert!(revisions[0].id > revisions[1].id);
    assert_eq!(second.content(&path, a.id).unwrap(), b"first");
    assert_eq!(second.content(&path, b.id).unwrap(), b"second");
}

#[test]
fn record_quarantines_an_unreadable_index_and_does_not_reuse_revision_ids() {
    let sandbox = Sandbox::new();
    let path = sandbox.project.join("file.txt");
    let store = sandbox.open(Retention::default());
    let old = store.record(&path, b"old").unwrap().unwrap();
    let index = sandbox.indexes().pop().unwrap();
    let blob = sandbox.objects().pop().unwrap();
    fs::write(&index, []).unwrap();
    assert!(matches!(
        store.revisions(&path),
        Err(HistoryError::Corrupt(_))
    ));
    assert!(matches!(
        store.content(&path, old.id),
        Err(HistoryError::Corrupt(_))
    ));
    drop(store);

    let store = sandbox.open(Retention::default());
    let fresh = store.record(&path, b"fresh").unwrap().unwrap();
    let prefix = format!("{}.corrupt-", index.file_name().unwrap().to_string_lossy());
    let quarantined = sandbox.indexes().into_iter().find(|path| {
        path.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(&prefix)
    });
    let quarantined = quarantined.expect("the original unreadable index must be preserved");
    assert!(fs::read(quarantined).unwrap().is_empty());
    assert_eq!(fs::read(blob).unwrap(), b"old");
    assert!(fresh.id > old.id);
    assert_eq!(store.revisions(&path).unwrap(), [fresh]);
    assert!(matches!(
        store.content(&path, old.id),
        Err(HistoryError::NoSuchRevision)
    ));
}

#[test]
fn opening_requires_sync_access_to_new_store_directory_parents() {
    let sandbox = Sandbox::new();
    let parent = sandbox.app_support.parent().unwrap();
    let permissions = fs::metadata(parent).unwrap().permissions();
    fs::set_permissions(parent, fs::Permissions::from_mode(0o300)).unwrap();
    let privileged = fs::File::open(parent).is_ok();
    let result = HistoryStore::open(&sandbox.app_support.join("nested"), Retention::default());
    fs::set_permissions(parent, permissions).unwrap();
    if !privileged {
        assert!(
            matches!(result, Err(HistoryError::Io(error)) if error.kind() == io::ErrorKind::PermissionDenied)
        );
    }
}

#[test]
fn recording_requires_sync_access_to_the_new_shards_parent() {
    let sandbox = Sandbox::new();
    let store = sandbox.open(Retention::default());
    let path = sandbox.project.join("file.txt");
    let objects = sandbox.app_support.join("local-history/v1/objects");
    let permissions = fs::metadata(&objects).unwrap().permissions();
    fs::set_permissions(&objects, fs::Permissions::from_mode(0o300)).unwrap();
    let privileged = fs::File::open(&objects).is_ok();
    let result = store.record(&path, b"first");
    fs::set_permissions(&objects, permissions).unwrap();
    if !privileged {
        assert!(
            matches!(result, Err(HistoryError::Io(error)) if error.kind() == io::ErrorKind::PermissionDenied)
        );
        assert!(store.revisions(&path).unwrap().is_empty());
        assert!(store.record(&path, b"first").unwrap().is_some());
    }
}
