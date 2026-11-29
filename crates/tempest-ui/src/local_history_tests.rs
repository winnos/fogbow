use crate::{
    foundation::Foundation,
    git_test_support::Fixture,
    local_history::Recorder,
    refactor_test_support::{Workbench, edit_file},
    state::{
        settings::{self, Settings},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{Entity, TestAppContext};
use serde_json::json;
use std::{
    fs,
    path::Path,
    sync::{Arc, mpsc},
    time::{Duration, SystemTime},
};
use tempest_history::{Capture, EventKind, ExternalChange, ProjectHistory, Retention};
use tempest_text::{Change, EditKind, SelectionSet, Transaction};

const FILE: &str = "notes.txt";

fn open_shell(cx: &mut TestAppContext) -> Entity<Foundation> {
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
    });
    cx.add_window(Foundation::new).root(cx).unwrap()
}

fn attach(owner: &Entity<Foundation>, cx: &mut TestAppContext, root: &Path, support: &Path) {
    owner.update(cx, |view, cx| {
        view.open_project(root.to_owned(), cx);
        view.begin_folder_trust(support.to_owned(), cx);
    });
    cx.run_until_parked();
}

fn recorder(owner: &Entity<Foundation>, cx: &TestAppContext) -> Recorder {
    owner.read_with(cx, |view, _| {
        view.history_recorder().expect("project recorder")
    })
}

fn fixture(cx: &mut TestAppContext) -> (tempfile::TempDir, Workbench) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    fs::create_dir(&root).unwrap();
    let mut work = Workbench::new(&root, cx);
    work.update(|view, _, cx| view.begin_folder_trust(temp.path().join("support"), cx));
    work.settle();
    (temp, work)
}

fn history(work: &Workbench) -> Recorder {
    work.read(|view, _| view.history_recorder().expect("project recorder"))
}

fn flush(recorder: &Recorder) {
    recorder.flush_for_test();
}

fn snapshots(recorder: &Recorder) -> Vec<(EventKind, Vec<u8>)> {
    flush(recorder);
    let history = recorder.history();
    history
        .events()
        .unwrap()
        .into_iter()
        .map(|event| {
            assert_eq!(event.path.as_deref(), Some(Path::new(FILE)));
            (
                event.kind,
                history
                    .content(event.object.as_deref().unwrap(), event.len)
                    .unwrap(),
            )
        })
        .collect()
}

fn edit(work: &mut Workbench, text: &str) {
    work.update(|view, _, _| {
        let doc = view.documents.active.unwrap();
        let doc = view.documents.get_mut(doc).unwrap();
        let len = doc.buffer.as_ref().unwrap().len_bytes();
        doc.apply(
            &Transaction::new(
                vec![Change::new(0..len, text)],
                SelectionSet::caret(0),
                SelectionSet::caret(0),
            ),
            EditKind::Isolated,
            Duration::ZERO,
        )
        .unwrap();
    });
}

fn save(work: &mut Workbench, force: bool) {
    work.update(|view, _, cx| {
        assert!(view.start_save(view.documents.active.unwrap(), false, force, cx))
    });
    work.settle();
}

fn external_write(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).unwrap();
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(42))
        .unwrap();
}

#[gpui::test]
fn history_opens_without_trust_or_a_repository(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let support = temp.path().join("support");
    fs::create_dir(&root).unwrap();
    let owner = open_shell(cx);
    attach(&owner, cx, &root, &support);
    owner.read_with(cx, |view, _| {
        assert_eq!(view.server_trust(), None);
        assert!(view.git.session.is_none());
    });
    assert_eq!(
        recorder(&owner, cx).history().root(),
        root.canonicalize().unwrap()
    );
    assert!(support.join("local-history/v1").is_dir());
    assert!(fs::read_dir(root).unwrap().next().is_none());
}

#[gpui::test]
fn projectless_workbench_has_no_recorder(cx: &mut TestAppContext) {
    let owner = open_shell(cx);
    owner.update(cx, |view, cx| view.sync_local_history(cx));
    cx.run_until_parked();
    owner.read_with(cx, |view, _| assert!(view.history_recorder().is_none()));
}

#[gpui::test]
fn switching_projects_drains_the_old_worker(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("first");
    let second = temp.path().join("second");
    let support = temp.path().join("support");
    fs::create_dir(&first).unwrap();
    fs::create_dir(&second).unwrap();
    let owner = open_shell(cx);
    attach(&owner, cx, &first, &support);
    let old = recorder(&owner, cx);
    let old_store = old.history();
    let (release, waiting) = mpsc::channel();
    old.run(move |_, _| waiting.recv_timeout(Duration::from_secs(5)).unwrap());
    old.record(EventKind::Label, Some("Old project".into()), Vec::new());
    drop(old);
    let exits = owner.update(cx, |view, cx| view.kill_child_processes(cx));
    release.send(()).unwrap();
    futures::executor::block_on(futures::future::join_all(exits));
    assert_eq!(
        old_store.events().unwrap()[0].label.as_deref(),
        Some("Old project")
    );

    // Project switch replaces the workbench after its outstanding exits.
    let next = cx.add_window(Foundation::new).root(cx).unwrap();
    attach(&next, cx, &second, &support);
    assert_eq!(
        recorder(&next, cx).history().root(),
        second.canonicalize().unwrap()
    );
    assert!(recorder(&next, cx).history().events().unwrap().is_empty());
    owner.read_with(cx, |view, _| assert!(view.history_recorder().is_none()));
}

#[gpui::test]
fn retention_change_reopens_history_and_git_uses_the_setting(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let fixture = Fixture::new();
    fixture.commit_file(FILE, "newest");
    let path = fixture.root.join(FILE);
    let owner = open_shell(cx);
    attach(&owner, cx, &fixture.root, &fixture.support);
    let original = recorder(&owner, cx).history();
    let options = settings::load(
        &Settings::default(),
        Some(r#"{"localHistory.maxAgeDays":30}"#),
    );
    owner.update(cx, |view, cx| view.apply_settings(options, cx));
    cx.run_until_parked();
    let reopened = recorder(&owner, cx).history();
    assert!(!Arc::ptr_eq(&original, &reopened));

    let retention = Retention {
        max_age_days: 30,
        ..Retention::default()
    };
    let seeded =
        ProjectHistory::open_with_clock(&fixture.support, &fixture.root, retention, || {
            SystemTime::now() - Duration::from_secs(14 * 86400)
        })
        .unwrap();
    for bytes in [b"older".as_slice(), b"newest"] {
        seeded
            .record(
                EventKind::Save,
                None,
                &[Capture::Content {
                    path: Path::new(FILE),
                    bytes,
                }],
            )
            .unwrap();
    }
    owner.update(cx, |view, cx| view.answer_folder_trust(true, cx));
    cx.run_until_parked();
    let git_before = owner.read_with(cx, |view, _| {
        let git = view.git.history(retention).expect("trusted Git session");
        assert_eq!(git.revisions(&path).unwrap().len(), 2);
        git
    });

    let options = settings::load(
        &Settings::default(),
        Some(r#"{"localHistory.maxAgeDays":3}"#),
    );
    owner.update(cx, |view, cx| view.apply_settings(options, cx));
    cx.run_until_parked();
    let retention = Retention {
        max_age_days: 3,
        ..retention
    };
    owner.read_with(cx, |view, _| {
        let git = view
            .git
            .history(retention)
            .expect("Git history after settings change");
        assert!(!Arc::ptr_eq(&git_before, &git));
        assert_eq!(git.revisions(&path).unwrap().len(), 1);
        view.git.session.as_ref().unwrap().drain();
    });
    cx.run_until_parked();
}

#[test]
fn history_settings_enforce_both_ranges() {
    let defaults = Settings::default();
    for (key, below, above, min, max) in [
        ("localHistory.maxAgeDays", 0, 366, 1, 365),
        ("localHistory.maxSizeMB", 15, 4097, 16, 4096),
    ] {
        for value in [below, above] {
            let source = format!(r#"{{"{key}":{value}}}"#);
            let error = settings::load(&defaults, Some(&source)).unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains(&format!("{key} must be between {min} and {max}"))
            );
        }
    }
}

#[gpui::test]
fn first_save_keeps_the_exact_disk_baseline_and_saved_bytes(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write(FILE, b"before\r\n");
    work.open(&path);
    edit(&mut work, "after\n");
    save(&mut work, false);
    work.update(|view, _, _| view.flush_local_history_for_test(cx));
    assert_eq!(fs::read(path).unwrap(), b"after\r\n");
    assert_eq!(
        snapshots(&history(&work)),
        [
            (EventKind::Baseline, b"before\r\n".to_vec()),
            (EventKind::Save, b"after\r\n".to_vec()),
        ]
    );
}

#[gpui::test]
fn second_save_adds_one_revision_and_unchanged_text_adds_none(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write(FILE, "one");
    work.open(&path);
    edit(&mut work, "two");
    save(&mut work, false);
    edit(&mut work, "three");
    save(&mut work, false);
    save(&mut work, false);
    assert_eq!(
        snapshots(&history(&work)),
        [
            (EventKind::Baseline, b"one".to_vec()),
            (EventKind::Save, b"two".to_vec()),
            (EventKind::Save, b"three".to_vec()),
        ]
    );
}

#[gpui::test]
fn refactor_save_keeps_the_baseline_and_saved_bytes(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    work.update(|view, _, cx| view.answer_folder_trust(false, cx));
    work.settle();
    let path = work.write(FILE, "old");
    work.open(&path);
    let plan = work.plan(json!({"documentChanges": [edit_file(&path, 3, "new", None)]}));
    work.apply(plan, "Rename");
    assert_eq!(fs::read(path).unwrap(), b"new");
    assert_eq!(
        snapshots(&history(&work)),
        [
            (EventKind::Baseline, b"old".to_vec()),
            (EventKind::Save, b"new".to_vec()),
        ]
    );
}

#[gpui::test]
fn conflicted_save_records_nothing_and_leaves_no_suppression(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write(FILE, "before");
    work.open(&path);
    edit(&mut work, "attempt");
    external_write(&path, b"external");
    save(&mut work, false);
    let recorder = history(&work);
    assert!(snapshots(&recorder).is_empty());
    assert_eq!(fs::read(&path).unwrap(), b"external");
    external_write(&path, b"attempt");
    recorder.run(|history, expected| {
        assert!(
            history
                .record_external(&[change()], expected)
                .unwrap()
                .is_some()
        );
    });
    assert_eq!(
        snapshots(&recorder),
        [(EventKind::External, b"attempt".to_vec())]
    );
}

#[gpui::test]
fn oversized_save_still_writes_without_recording(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write(FILE, "small");
    work.open(&path);
    let large = "x".repeat(8 * 1024 * 1024 + 1);
    edit(&mut work, &large);
    save(&mut work, false);
    assert_eq!(fs::read(&path).unwrap(), large.as_bytes());
    assert!(snapshots(&history(&work)).is_empty());
}

#[gpui::test]
fn overwriting_invalid_utf8_on_disk_still_saves_without_recording(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write(FILE, "before");
    work.open(&path);
    edit(&mut work, "fixed");
    external_write(&path, b"\xff");
    save(&mut work, true);
    assert_eq!(fs::read(path).unwrap(), b"fixed");
    assert!(snapshots(&history(&work)).is_empty());
}

fn change() -> ExternalChange {
    ExternalChange {
        path: FILE.into(),
        removed: false,
        before: None,
    }
}

#[gpui::test]
fn expected_save_write_suppresses_the_watcher_echo(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write(FILE, "old");
    work.open(&path);
    edit(&mut work, "new");
    save(&mut work, false);
    let recorder = history(&work);
    flush(&recorder);

    // Move the newest revision away from the saved bytes so the store's
    // unchanged-content check cannot account for suppression.
    recorder.record(
        EventKind::Refactor,
        None,
        vec![(path, b"other revision".to_vec())],
    );
    recorder.run(|history, expected| {
        assert!(
            history
                .record_external(&[change()], expected)
                .unwrap()
                .is_none()
        );
    });
    assert_eq!(snapshots(&recorder).len(), 3);
}

#[gpui::test]
fn save_keeps_external_bytes_even_when_a_watcher_job_is_queued(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture(cx);
    let path = work.write(FILE, "old");
    work.open(&path);
    edit(&mut work, "first save");
    save(&mut work, false);
    let recorder = history(&work);
    flush(&recorder);

    external_write(&path, b"outside edit");
    let (release, waiting) = mpsc::channel();
    recorder.run(move |_, _| waiting.recv_timeout(Duration::from_secs(5)).unwrap());
    let (observed, observation) = mpsc::channel();
    recorder.run_external(move |history, expected| {
        observed
            .send(history.record_external(&[change()], expected).unwrap())
            .unwrap();
    });
    edit(&mut work, "second save");
    save(&mut work, true);
    assert_eq!(fs::read(path).unwrap(), b"second save");
    release.send(()).unwrap();
    assert_eq!(
        observation.recv_timeout(Duration::from_secs(5)).unwrap(),
        None
    );
    assert_eq!(
        snapshots(&recorder),
        [
            (EventKind::Baseline, b"old".to_vec()),
            (EventKind::Save, b"first save".to_vec()),
            (EventKind::External, b"outside edit".to_vec()),
            (EventKind::Save, b"second save".to_vec()),
        ]
    );
}

#[gpui::test]
fn symlinked_tmp_root_maps_saves_and_excludes_escaping_symlinks(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let root = temp.path().join("project");
    let outside = temp.path().join("outside");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join(FILE), b"outside").unwrap();
    std::os::unix::fs::symlink(outside.join(FILE), root.join("leaf.txt")).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("escape")).unwrap();
    let mut work = Workbench::new(&root, cx);
    work.update(|view, _, cx| view.begin_folder_trust(temp.path().join("support"), cx));
    work.settle();
    let recorder = history(&work);
    let path = root.join(FILE);
    fs::write(&path, b"before").unwrap();
    assert_eq!(recorder.read_before(&path), Some(b"before".to_vec()));
    for rejected in [root.join("leaf.txt"), root.join("escape").join(FILE)] {
        assert!(recorder.read_before(&rejected).is_none());
        recorder.record(
            EventKind::Refactor,
            None,
            vec![(rejected, b"outside".to_vec())],
        );
    }
    work.open(&path.canonicalize().unwrap());
    edit(&mut work, "after");
    save(&mut work, false);
    assert_eq!(snapshots(&recorder).len(), 2);
}
