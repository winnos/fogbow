#[path = "../../../fogbow-project/tests/support/migration_snapshot.rs"]
mod migration_snapshot;

use fogbow_history::{HistoryStore, Retention};
use fogbow_project::{
    migration::{Outcome, migrate_root},
    path_key,
};
use migration_snapshot::snapshot;
use std::fs;

#[test]
fn legacy_scratch_rekey_copies_history_under_both_path_keys() {
    let temp = tempfile::tempdir().unwrap();
    let old = temp.path().join("Tempest");
    let new = temp.path().join("Fogbow");
    let scratch = old.join("scratches/a.ts");
    fs::create_dir_all(scratch.parent().unwrap()).unwrap();
    fs::write(&scratch, b"first").unwrap();
    let history = HistoryStore::open(&old, Retention::default()).unwrap();
    let first = history.record(&scratch, b"first").unwrap().unwrap();
    fs::write(&scratch, b"second").unwrap();
    let second = history.record(&scratch, b"second").unwrap().unwrap();
    let before = snapshot(&old);
    let outcome = migrate_root(&old, &new);
    let Outcome::Migrated(report) = outcome else {
        panic!("{outcome:?}")
    };
    assert_eq!(snapshot(&old), before);

    let new_scratch = new.join("scratches/a.ts");
    let migrated = HistoryStore::open(&new, Retention::default()).unwrap();
    for (store, path) in [(&migrated, &new_scratch), (&history, &scratch)] {
        assert_eq!(
            store.revisions(path).unwrap(),
            [second.clone(), first.clone()]
        );
        assert_eq!(store.content(path, first.id).unwrap(), b"first");
        assert_eq!(store.content(path, second.id).unwrap(), b"second");
    }
    assert_eq!(report.rekeyed, 1);
    let old_key = path_key(&scratch.canonicalize().unwrap());
    let new_key = path_key(&new_scratch.canonicalize().unwrap());
    let index = new.join("local-history/v1/files");
    assert_eq!(
        snapshot(&index.join(format!("{old_key}.json"))),
        snapshot(&index.join(format!("{new_key}.json")))
    );
    assert_eq!(snapshot(&old), before);
}
