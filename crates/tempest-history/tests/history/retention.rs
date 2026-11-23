use crate::support::Sandbox;
use std::fs;
use tempest_history::{HistoryError, Retention};

#[test]
fn evicts_the_oldest_revisions_across_files_to_meet_the_size_cap() {
    let sandbox = Sandbox::new();
    let store = sandbox.open(Retention {
        max_age_days: 0,
        max_total_bytes: 1024 * 1024,
    });
    let a = sandbox.project.join("a.txt");
    let b = sandbox.project.join("b.txt");
    let revisions: Vec<_> = [&a, &b, &a, &b, &a, &b]
        .into_iter()
        .enumerate()
        .map(|(i, path)| {
            store
                .record(path, &vec![i as u8; 256 * 1024])
                .unwrap()
                .unwrap()
        })
        .collect();

    store.prune().unwrap();

    assert_eq!(store.revisions(&a).unwrap(), [revisions[4], revisions[2]]);
    assert_eq!(store.revisions(&b).unwrap(), [revisions[5], revisions[3]]);
    assert_eq!(sandbox.objects().len(), 4);
}

#[test]
fn counts_shared_objects_once_and_preserves_the_newest_when_it_exceeds_the_cap() {
    let sandbox = Sandbox::new();
    let keep = Retention {
        max_age_days: 0,
        max_total_bytes: 8,
    };
    let store = sandbox.open(keep);
    let a = sandbox.project.join("a.txt");
    let b = sandbox.project.join("b.txt");
    let shared = store.record(&a, b"same").unwrap().unwrap();
    let newest_a = store.record(&a, b"next").unwrap().unwrap();
    let newest_b = store.record(&b, b"same").unwrap().unwrap();

    store.prune().unwrap();
    assert_eq!(store.revisions(&a).unwrap(), [newest_a, shared]);

    let smaller = sandbox.open(Retention {
        max_total_bytes: 1,
        ..keep
    });
    assert_eq!(smaller.revisions(&a).unwrap(), [newest_a]);
    assert_eq!(smaller.revisions(&b).unwrap(), [newest_b]);
    assert_eq!(smaller.content(&a, newest_a.id).unwrap(), b"next");
    assert_eq!(smaller.content(&b, newest_b.id).unwrap(), b"same");
    assert_eq!(sandbox.objects().len(), 2);
}

#[test]
fn protects_objects_when_an_active_or_quarantined_index_is_unreadable() {
    let sandbox = Sandbox::new();
    let store = sandbox.open(Retention::default());
    let path = sandbox.project.join("file.txt");
    store.record(&path, b"original").unwrap().unwrap();
    let index = sandbox.indexes().pop().unwrap();
    let old_blob = sandbox.objects().pop().unwrap();
    fs::write(&index, []).unwrap();
    let result = store.prune();
    assert_eq!(
        fs::read(&old_blob).expect("active unreadable index must protect its blob"),
        b"original"
    );
    assert!(matches!(result, Err(HistoryError::Corrupt(_))));
    drop(store);

    let store = sandbox.open(Retention::default());
    store.record(&path, b"replacement").unwrap().unwrap();
    let result = store.prune();
    assert_eq!(
        fs::read(&old_blob).expect("quarantined unreadable index must protect its blob"),
        b"original"
    );
    assert!(matches!(result, Err(HistoryError::Corrupt(_))));
    assert_eq!(sandbox.objects().len(), 2);
}

#[test]
fn sweeps_an_object_orphaned_by_an_unpublished_index() {
    let sandbox = Sandbox::new();
    let store = sandbox.open(Retention {
        max_age_days: 0,
        max_total_bytes: 0,
    });
    let path = sandbox.project.join("file.txt");
    store.record(&path, b"orphan").unwrap().unwrap();
    fs::remove_file(sandbox.indexes().pop().unwrap()).unwrap();
    let blob = sandbox.objects().pop().unwrap();

    store.prune().unwrap();

    assert!(!blob.exists());
}
