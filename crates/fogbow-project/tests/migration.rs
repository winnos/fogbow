#[path = "support/migration_snapshot.rs"]
mod migration_snapshot;

use fogbow_project::migration::{self, Outcome};
use migration_snapshot::snapshot;
use serde_json::{Value, json};
use std::{
    fs::{self, File, FileTimes, Permissions},
    os::unix::{
        fs::{PermissionsExt, symlink},
        net::UnixListener,
    },
    path::{Path, PathBuf},
    sync::Barrier,
    time::{Duration, UNIX_EPOCH},
};

struct Roots {
    temp: tempfile::TempDir,
    old: PathBuf,
    new: PathBuf,
}

impl Roots {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let old = temp.path().join("Tempest");
        let new = temp.path().join("Fogbow");
        Self { temp, old, new }
    }

    fn sibling(&self, name: &str) -> PathBuf {
        self.temp.path().join(name)
    }

    fn seed_old(&self) {
        fs::create_dir(&self.old).unwrap();
        fs::write(self.old.join("settings.json"), b"old").unwrap();
    }

    fn seed_new(&self) {
        fs::create_dir(&self.new).unwrap();
        fs::write(self.new.join("settings.json"), b"new").unwrap();
    }

    fn pending(&self, value: Value) {
        fs::write(
            self.sibling(".Fogbow.migration-pending.json"),
            value.to_string(),
        )
        .unwrap();
    }

    fn migrate(&self) -> Outcome {
        let before = snapshot(&self.old);
        let outcome = migration::migrate_root(&self.old, &self.new);
        assert_eq!(snapshot(&self.old), before, "old root was changed");
        outcome
    }

    fn no_work_files(&self) {
        for name in [
            ".Fogbow.migrating",
            ".Fogbow.migrating.lock",
            ".Fogbow.migration-pending.json",
        ] {
            assert!(
                fs::symlink_metadata(self.sibling(name)).is_err(),
                "{name} remains"
            );
        }
    }
}

fn marker(root: &Path) -> Value {
    serde_json::from_slice(&fs::read(root.join(".migration.json")).unwrap()).unwrap()
}

fn assert_copy(old: &Path, new: &Path) {
    let mut copied = snapshot(new);
    assert!(copied.remove(Path::new(".migration.json")).is_some());
    assert_eq!(copied, snapshot(old));
}

#[test]
fn fresh_install_marks_the_root_and_prevents_later_import() {
    let roots = Roots::new();
    assert!(matches!(roots.migrate(), Outcome::Fresh));
    assert_eq!(marker(&roots.new)["source"], Value::Null);
    fs::write(roots.new.join("settings.json"), b"live").unwrap();
    roots.seed_old();
    assert!(matches!(roots.migrate(), Outcome::AlreadyPresent));
    assert_eq!(fs::read(roots.new.join("settings.json")).unwrap(), b"live");
    roots.no_work_files();
}

#[test]
fn old_only_copies_complete_tree_modes_times_and_marker() {
    let roots = Roots::new();
    roots.seed_old();
    let settings = roots.old.join("settings.json");
    let private = roots.old.join("clipboard-history.json");
    fs::write(&private, b"private test fixture").unwrap();
    fs::set_permissions(&settings, Permissions::from_mode(0o644)).unwrap();
    fs::set_permissions(&private, Permissions::from_mode(0o600)).unwrap();
    let objects = roots.old.join("local-history/v1/objects/ab");
    fs::create_dir_all(&objects).unwrap();
    fs::set_permissions(&objects, Permissions::from_mode(0o700)).unwrap();
    fs::write(objects.join("cd"), b"revision bytes").unwrap();
    fs::create_dir(roots.old.join("empty")).unwrap();
    let time = UNIX_EPOCH + Duration::from_secs(1_550_000_000);
    for path in [&settings, &objects] {
        File::open(path)
            .unwrap()
            .set_times(FileTimes::new().set_modified(time))
            .unwrap();
    }
    let outcome = roots.migrate();
    assert!(matches!(outcome, Outcome::Migrated(_)), "{outcome:?}");
    assert_copy(&roots.old, &roots.new);
    let marker = marker(&roots.new);
    assert_eq!(marker["source"], roots.old.to_str().unwrap());
    assert_eq!(
        marker["resolved_source"],
        roots.old.canonicalize().unwrap().to_str().unwrap()
    );
    assert_eq!(marker["entries"], 8);
    assert_eq!(marker["bytes"], 3 + 20 + 14);
    assert!(marker["completed_at"].is_u64());
    assert!(marker["elapsed_ms"].is_u64());
    assert!(marker["version"].is_string());
    roots.no_work_files();
}

#[test]
fn unmarked_destination_is_parked_and_missing_entries_are_carried_over() {
    let roots = Roots::new();
    roots.seed_old();
    roots.seed_new();
    fs::create_dir(roots.new.join("js-debug")).unwrap();
    fs::write(roots.new.join("js-debug/adapter"), b"adapter").unwrap();
    let before = snapshot(&roots.new);
    let outcome = roots.migrate();
    let Outcome::Migrated(report) = outcome else {
        panic!("{outcome:?}");
    };
    let parked = report.set_aside.unwrap();
    assert!(parked.starts_with("Fogbow.before-migration-"));
    assert_eq!(snapshot(&roots.sibling(&parked)), before);
    assert_eq!(fs::read(roots.new.join("settings.json")).unwrap(), b"old");
    assert_eq!(
        fs::read(roots.new.join("js-debug/adapter")).unwrap(),
        b"adapter"
    );
    let record = marker(&roots.new);
    assert_eq!(record["set_aside"], parked);
    assert_eq!(record["carried_over"], json!(["js-debug"]));
    roots.no_work_files();
}

#[test]
fn review_r1_keeps_a_migrated_root_after_it_moves_behind_a_symlink() {
    let roots = Roots::new();
    roots.seed_old();
    assert!(matches!(roots.migrate(), Outcome::Migrated(_)));
    let moved = roots.sibling("moved-fogbow");
    fs::write(roots.new.join("settings.json"), b"fogbow-era").unwrap();
    fs::rename(&roots.new, &moved).unwrap();
    symlink(&moved, &roots.new).unwrap();
    let before = snapshot(&moved);

    let outcome = roots.migrate();
    assert!(matches!(outcome, Outcome::AlreadyPresent), "{outcome:?}");
    assert_eq!(fs::read_link(&roots.new).unwrap(), moved);
    assert_eq!(snapshot(&moved), before);
    assert_eq!(
        fs::read(roots.new.join("settings.json")).unwrap(),
        b"fogbow-era"
    );
    roots.no_work_files();
}

#[test]
fn review_r1_carries_an_adapter_from_a_parked_symlinked_root() {
    let roots = Roots::new();
    roots.seed_old();
    let moved = roots.sibling("moved-fogbow");
    fs::create_dir_all(moved.join("js-debug")).unwrap();
    fs::write(moved.join("js-debug/adapter"), b"adapter").unwrap();
    symlink("moved-fogbow", &roots.new).unwrap();
    let before = snapshot(&moved);

    let outcome = roots.migrate();
    let Outcome::Migrated(report) = outcome else {
        panic!("{outcome:?}");
    };
    let parked = roots.sibling(&report.set_aside.unwrap());
    assert_eq!(fs::read_link(&parked).unwrap(), Path::new("moved-fogbow"));
    assert_eq!(
        fs::read(roots.new.join("js-debug/adapter")).as_deref().ok(),
        Some(b"adapter".as_slice())
    );
    assert_eq!(snapshot(&moved), before);
    roots.no_work_files();
}

#[test]
fn review_r2_carried_over_links_resolve_to_the_fogbow_copy() {
    let roots = Roots::new();
    roots.seed_old();
    fs::create_dir(roots.old.join("shared")).unwrap();
    roots.seed_new();
    symlink("../Tempest/shared", roots.new.join("scratches")).unwrap();
    symlink(roots.old.join("shared"), roots.new.join("absolute")).unwrap();

    assert!(matches!(roots.migrate(), Outcome::Migrated(_)));
    let shared = roots.new.join("shared").canonicalize().unwrap();
    for name in ["scratches", "absolute"] {
        assert_eq!(
            roots.new.join(name).canonicalize().unwrap(),
            shared,
            "{name}"
        );
    }
}

#[test]
fn partial_staging_is_discarded_and_next_launch_is_idempotent() {
    let roots = Roots::new();
    roots.seed_old();
    let staging = roots.sibling(".Fogbow.migrating");
    fs::create_dir(&staging).unwrap();
    fs::write(staging.join("settings.json"), b"partial").unwrap();
    fs::write(staging.join("stray"), b"should not publish").unwrap();
    fs::write(roots.sibling(".Fogbow.migrating.lock"), b"").unwrap();
    roots.pending(json!({"state": "copying"}));
    assert!(matches!(roots.migrate(), Outcome::Migrated(_)));
    assert_copy(&roots.old, &roots.new);
    roots.no_work_files();
    let before = snapshot(&roots.new);
    assert!(matches!(roots.migrate(), Outcome::AlreadyPresent));
    assert_eq!(snapshot(&roots.new), before);
}

#[test]
fn symlinked_old_root_and_internal_links_are_copied_safely() {
    let roots = Roots::new();
    let elsewhere = tempfile::tempdir_in("/tmp").unwrap();
    let source = elsewhere.path().join("source");
    let external = elsewhere.path().join("external");
    fs::write(&external, b"outside").unwrap();
    fs::create_dir_all(source.join("child")).unwrap();
    fs::write(source.join("item"), b"inside").unwrap();
    symlink(&external, source.join("outside")).unwrap();
    symlink("item", source.join("sibling")).unwrap();
    symlink(source.join("item"), source.join("absolute")).unwrap();
    symlink("../external", source.join("escaping")).unwrap();
    symlink("missing", source.join("dangling")).unwrap();
    symlink("..", source.join("child/ancestor")).unwrap();
    symlink(&source, &roots.old).unwrap();
    let before = snapshot(elsewhere.path());
    let Outcome::Migrated(report) = roots.migrate() else {
        panic!("migration failed")
    };
    assert_eq!(snapshot(elsewhere.path()), before);
    assert!(fs::symlink_metadata(&roots.new).unwrap().is_dir());
    assert_eq!(fs::read_link(roots.new.join("outside")).unwrap(), external);
    assert_eq!(
        fs::read_link(roots.new.join("sibling")).unwrap(),
        Path::new("item")
    );
    assert_eq!(
        fs::read_link(roots.new.join("absolute")).unwrap(),
        roots.new.canonicalize().unwrap().join("item")
    );
    assert_eq!(
        fs::read_link(roots.new.join("escaping")).unwrap(),
        external.canonicalize().unwrap()
    );
    assert_eq!(
        fs::read_link(roots.new.join("dangling")).unwrap(),
        Path::new("missing")
    );
    assert_eq!(
        fs::read_link(roots.new.join("child/ancestor")).unwrap(),
        Path::new("..")
    );
    assert_eq!(report.entries, 8);

    // If the old root is reached through the staging name, removing staging
    // would break the old root even if that entry is itself a symlink.
    let overlap = Roots::new();
    let stage = overlap.sibling(".Fogbow.migrating");
    symlink(&source, &stage).unwrap();
    symlink(&stage, &overlap.old).unwrap();
    let before_overlap = snapshot(overlap.temp.path());
    assert!(matches!(overlap.migrate(), Outcome::Failed(_)));
    assert_eq!(snapshot(overlap.temp.path()), before_overlap);
    assert_eq!(snapshot(elsewhere.path()), before);
}

#[test]
fn relative_links_that_resolve_into_tempest_point_at_the_fogbow_copy() {
    let roots = Roots::new();
    roots.seed_old();
    fs::create_dir_all(roots.old.join("nested/deeper")).unwrap();
    fs::create_dir(roots.old.join("shared")).unwrap();
    symlink("../Tempest/shared", roots.old.join("scratches")).unwrap();
    symlink("Tempest", roots.sibling("alias")).unwrap();
    symlink(
        "../../../alias/shared",
        roots.old.join("nested/deeper/link"),
    )
    .unwrap();
    fs::write(roots.sibling("outside"), b"external").unwrap();
    symlink("../outside", roots.old.join("external")).unwrap();
    assert!(matches!(roots.migrate(), Outcome::Migrated(_)));
    let shared = roots.new.join("shared").canonicalize().unwrap();
    assert_eq!(roots.new.join("scratches").canonicalize().unwrap(), shared);
    assert_eq!(
        roots.new.join("nested/deeper/link").canonicalize().unwrap(),
        shared
    );
    assert_eq!(
        fs::read_link(roots.new.join("external")).unwrap(),
        Path::new("../outside")
    );
    assert_eq!(
        fs::read_link(roots.old.join("scratches")).unwrap(),
        Path::new("../Tempest/shared")
    );
}

#[test]
fn migration_refuses_a_source_that_reaches_external_data_through_staging() {
    let roots = Roots::new();
    let external = roots.sibling("external");
    fs::create_dir(&external).unwrap();
    fs::write(external.join("original"), b"keep").unwrap();
    let staging = roots.sibling(".Fogbow.migrating");
    fs::create_dir(&staging).unwrap();
    symlink(&external, staging.join("alias")).unwrap();
    symlink(".Fogbow.migrating/alias", &roots.old).unwrap();
    roots.pending(json!({"state": "copying"}));
    let before = snapshot(roots.temp.path());
    let outcome = migration::migrate_root(&roots.old, &roots.new);
    assert!(matches!(outcome, Outcome::Failed(_)), "{outcome:?}");
    assert_eq!(snapshot(roots.temp.path()), before);
    assert_eq!(fs::read(roots.old.join("original")).unwrap(), b"keep");
}

#[test]
fn unreadable_entries_and_special_files_are_skipped_but_unreadable_root_fails() {
    let roots = Roots::new();
    roots.seed_old();
    let directory = roots.old.join("dir");
    fs::create_dir(&directory).unwrap();
    let file = roots.old.join("file");
    fs::write(&file, b"unreadable").unwrap();
    let socket = roots.old.join("sock");
    let _listener = UnixListener::bind(&socket).unwrap();
    for path in [&directory, &file] {
        fs::set_permissions(path, Permissions::from_mode(0)).unwrap();
    }
    let denied = File::open(&file).is_err();
    let outcome = roots.migrate();
    let mut skipped: Vec<_> = marker(&roots.new)["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["path"].as_str().unwrap().to_owned())
        .collect();
    for path in [&directory, &file] {
        assert_eq!(fs::metadata(path).unwrap().permissions().mode() & 0o777, 0);
        fs::set_permissions(path, Permissions::from_mode(0o700)).unwrap();
    }
    assert!(matches!(outcome, Outcome::Migrated(_)), "{outcome:?}");
    skipped.sort();
    assert_eq!(
        skipped,
        if denied {
            vec!["dir", "file", "sock"]
        } else {
            vec!["sock"]
        }
    );
    assert_eq!(fs::read(roots.new.join("settings.json")).unwrap(), b"old");
    if denied {
        assert!(!roots.new.join("dir").exists());
        assert!(!roots.new.join("file").exists());
        fs::rename(&roots.new, roots.sibling("previous-copy")).unwrap();
        fs::set_permissions(&roots.old, Permissions::from_mode(0)).unwrap();
        let outcome = roots.migrate();
        fs::set_permissions(&roots.old, Permissions::from_mode(0o700)).unwrap();
        assert!(matches!(outcome, Outcome::Failed(_)), "{outcome:?}");
        assert!(!roots.new.exists());
        let pending: Value = serde_json::from_slice(
            &fs::read(roots.sibling(".Fogbow.migration-pending.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(pending["state"], "failed");
    }
}

#[test]
fn later_launch_tops_up_only_skipped_entries_that_are_still_absent() {
    let roots = Roots::new();
    roots.seed_old();
    fs::create_dir(&roots.old.join("nested")).unwrap();
    for name in ["nested/recovered", "nested/conflict"] {
        let path = roots.old.join(name);
        fs::write(&path, b"old data").unwrap();
        fs::set_permissions(path, Permissions::from_mode(0)).unwrap();
    }
    assert!(matches!(roots.migrate(), Outcome::Migrated(_)));
    assert_eq!(marker(&roots.new)["skipped"].as_array().unwrap().len(), 2);
    for name in ["nested/recovered", "nested/conflict"] {
        fs::set_permissions(roots.old.join(name), Permissions::from_mode(0o600)).unwrap();
    }
    fs::write(roots.new.join("nested/conflict"), b"live data").unwrap();
    fs::write(roots.old.join("unrelated"), b"new legacy data").unwrap();
    assert!(matches!(roots.migrate(), Outcome::AlreadyPresent));
    assert_eq!(
        fs::read(roots.new.join("nested/recovered")).unwrap(),
        b"old data"
    );
    assert_eq!(
        fs::read(roots.new.join("nested/conflict")).unwrap(),
        b"live data"
    );
    assert!(!roots.new.join("unrelated").exists());
    assert_eq!(marker(&roots.new)["skipped"], json!([]));
    roots.no_work_files();
}

#[test]
fn concurrent_launches_publish_exactly_one_complete_copy() {
    let roots = Roots::new();
    roots.seed_old();
    for i in 0..30 {
        fs::write(roots.old.join(i.to_string()), b"fixture").unwrap();
    }
    let before = snapshot(&roots.old);
    let barrier = Barrier::new(2);
    let outcomes = std::thread::scope(|scope| {
        let run = || {
            barrier.wait();
            migration::migrate_root(&roots.old, &roots.new)
        };
        let first = scope.spawn(run);
        let second = scope.spawn(run);
        [first.join().unwrap(), second.join().unwrap()]
    });
    assert_eq!(
        outcomes
            .iter()
            .filter(|o| matches!(o, Outcome::Migrated(_)))
            .count(),
        1,
        "{outcomes:?}"
    );
    assert_eq!(
        outcomes
            .iter()
            .filter(|o| matches!(o, Outcome::AlreadyPresent))
            .count(),
        1,
        "{outcomes:?}"
    );
    assert_eq!(snapshot(&roots.old), before);
    assert_copy(&roots.old, &roots.new);
    roots.no_work_files();
}

#[test]
fn retry_preserves_failed_session_and_recovers_a_crash_after_parking() {
    let roots = Roots::new();
    roots.seed_old();
    roots.seed_new();
    fs::write(roots.new.join("recent-projects.json"), b"failed session").unwrap();
    roots.pending(json!({"state": "failed", "error": "disk full"}));
    let session = snapshot(&roots.new);
    let outcome = roots.migrate();
    let Outcome::Migrated(report) = outcome else {
        panic!("{outcome:?}")
    };
    let name = report.set_aside.unwrap();
    assert!(name.starts_with("Fogbow.before-migration-"));
    assert_eq!(snapshot(&roots.sibling(&name)), session);
    assert_eq!(marker(&roots.new)["set_aside"], name);
    assert_eq!(
        fs::read(roots.new.join("recent-projects.json")).unwrap(),
        b"failed session"
    );
    roots.no_work_files();

    fs::rename(&roots.new, roots.sibling("previous-copy")).unwrap();
    roots.pending(json!({"state": "copying", "set_aside": name}));
    assert!(matches!(roots.migrate(), Outcome::Migrated(_)));
    assert_eq!(snapshot(&roots.sibling(&name)), session);
    assert_eq!(marker(&roots.new)["set_aside"], name);
    assert_eq!(
        marker(&roots.new)["carried_over"],
        json!(["recent-projects.json"])
    );
    assert_eq!(
        fs::read(roots.new.join("recent-projects.json")).unwrap(),
        b"failed session"
    );
    roots.no_work_files();
}

#[test]
fn marker_with_pending_record_recovers_after_publication() {
    let roots = Roots::new();
    roots.seed_old();
    roots.seed_new();
    fs::write(roots.new.join(".migration.json"), b"{}").unwrap();
    roots.pending(json!({"state": "copying"}));
    let before = snapshot(&roots.new);
    assert!(matches!(roots.migrate(), Outcome::AlreadyPresent));
    assert_eq!(snapshot(&roots.new), before);
    roots.no_work_files();
}

#[test]
fn orphaned_pending_record_is_cleared_with_or_without_new_root() {
    let roots = Roots::new();
    roots.pending(json!({"state": "failed"}));
    assert!(matches!(roots.migrate(), Outcome::Fresh));
    assert_eq!(marker(&roots.new)["source"], Value::Null);
    let roots = Roots::new();
    roots.seed_new();
    roots.pending(json!({"state": "failed"}));
    assert!(matches!(roots.migrate(), Outcome::AlreadyPresent));
    assert_eq!(marker(&roots.new)["source"], Value::Null);
    assert_eq!(fs::read(roots.new.join("settings.json")).unwrap(), b"new");
    roots.no_work_files();
}

#[test]
fn a_dangling_legacy_root_preserves_pending_until_its_target_returns() {
    let roots = Roots::new();
    roots.seed_new();
    symlink("unmounted/Tempest", &roots.old).unwrap();
    let record = json!({"state": "failed", "error": "volume offline"});
    roots.pending(record.clone());
    let outcome = roots.migrate();
    assert!(matches!(outcome, Outcome::Failed(_)), "{outcome:?}");
    let pending = roots.sibling(".Fogbow.migration-pending.json");
    assert_eq!(fs::read_to_string(pending).unwrap(), record.to_string());
    let remounted = roots.sibling("unmounted/Tempest");
    fs::create_dir_all(&remounted).unwrap();
    fs::write(remounted.join("legacy"), b"reconnected").unwrap();
    assert!(matches!(roots.migrate(), Outcome::Migrated(_)));
    assert_eq!(fs::read(roots.new.join("legacy")).unwrap(), b"reconnected");
    roots.no_work_files();
}

#[test]
fn active_session_prevents_retry_from_replacing_live_data() {
    let roots = Roots::new();
    roots.seed_old();
    roots.seed_new();
    roots.pending(json!({"state": "failed"}));
    let before = snapshot(&roots.new);
    let session = File::create(roots.sibling(".Fogbow.session.lock")).unwrap();
    session.lock().unwrap();
    let outcome = roots.migrate();
    assert_eq!(snapshot(&roots.new), before, "{outcome:?}");
    assert!(roots.sibling(".Fogbow.migration-pending.json").is_file());
    drop(session);
    assert!(matches!(roots.migrate(), Outcome::Migrated(_)));
    assert_eq!(fs::read(roots.new.join("settings.json")).unwrap(), b"old");
}

#[test]
fn a_second_session_blocks_both_retries_after_the_first_session_exits() {
    let home = tempfile::tempdir().unwrap();
    let support = migration::support_root(home.path());
    let caches = migration::caches(home.path());
    for destination in [&support, &caches] {
        fs::create_dir_all(destination).unwrap();
        fs::write(destination.join("live"), b"keep").unwrap();
        let legacy = destination.with_file_name("Tempest");
        fs::create_dir(&legacy).unwrap();
        fs::write(legacy.join("legacy"), b"import").unwrap();
    }
    let first = migration::hold_session(&support).unwrap();
    let second = migration::hold_session(&support).unwrap();
    drop(first);
    let (_, outcomes) = migration::app_support(home.path());
    assert!(
        outcomes.iter().all(|outcome| matches!(outcome, Outcome::Failed(error) if error.kind() == std::io::ErrorKind::WouldBlock)),
        "{outcomes:?}"
    );
    for destination in [&support, &caches] {
        assert_eq!(fs::read(destination.join("live")).unwrap(), b"keep");
        assert!(!destination.join("legacy").exists());
    }
    drop(second);
    let (_, outcomes) = migration::app_support(home.path());
    assert!(
        outcomes
            .iter()
            .all(|outcome| matches!(outcome, Outcome::Migrated(_))),
        "{outcomes:?}"
    );
}

#[test]
fn lower_case_cache_is_selected_when_upper_case_is_absent() {
    for add_uppercase in [false, true] {
        let home = tempfile::tempdir().unwrap();
        let lower = home.path().join("Library/Caches/tempest");
        let upper = home.path().join("Library/Caches/Tempest");
        fs::create_dir_all(&lower).unwrap();
        fs::write(lower.join("adapter"), b"lower").unwrap();
        let distinct = !upper.exists();
        if add_uppercase && distinct {
            fs::create_dir(&upper).unwrap();
            fs::write(upper.join("adapter"), b"upper").unwrap();
        }
        let (_, [_, cache]) = migration::app_support(home.path());
        assert!(matches!(cache, Outcome::Migrated(_)), "{cache:?}");
        let destination = migration::caches(home.path());
        let expected: &[u8] = if add_uppercase && distinct {
            b"upper"
        } else {
            b"lower"
        };
        assert_eq!(fs::read(destination.join("adapter")).unwrap(), expected);
        let source = if !add_uppercase && distinct {
            &lower
        } else {
            &upper
        };
        assert_eq!(marker(&destination)["source"], source.to_str().unwrap());
        assert_eq!(fs::read(lower.join("adapter")).unwrap(), b"lower");
    }
}

#[test]
fn app_support_migrates_both_roots_using_only_the_supplied_home() {
    let home = tempfile::tempdir().unwrap();
    let old_support = home.path().join("Library/Application Support/Tempest");
    let old_cache = home.path().join("Library/Caches/Tempest");
    fs::create_dir_all(&old_support).unwrap();
    fs::create_dir_all(&old_cache).unwrap();
    fs::write(old_support.join("settings.json"), b"settings").unwrap();
    let lowercase_cache = home.path().join("Library/Caches/tempest");
    let cache_spelling = if lowercase_cache.is_dir() {
        lowercase_cache
    } else {
        old_cache.clone()
    };
    fs::write(cache_spelling.join("adapter"), b"cached").unwrap();
    let old = [snapshot(&old_support), snapshot(&old_cache)];
    let (support, outcomes) = migration::app_support(home.path());
    assert!(
        outcomes
            .iter()
            .all(|outcome| matches!(outcome, Outcome::Migrated(_))),
        "{outcomes:?}"
    );
    assert_eq!(
        support,
        home.path().join("Library/Application Support/Fogbow")
    );
    let cache = home.path().join("Library/Caches/Fogbow");
    assert_eq!(
        fs::read(support.join("settings.json")).unwrap(),
        b"settings"
    );
    assert_eq!(fs::read(cache.join("adapter")).unwrap(), b"cached");
    assert_copy(&old_support, &support);
    assert_copy(&old_cache, &cache);
    assert_eq!([snapshot(&old_support), snapshot(&old_cache)], old);
}
