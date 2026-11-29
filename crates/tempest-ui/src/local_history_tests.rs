use crate::{
    foundation::Foundation,
    git_test_support::Fixture,
    local_history::Recorder,
    state::{
        settings::{self, Settings},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{Entity, TestAppContext};
use std::{
    fs,
    path::Path,
    sync::{Arc, mpsc},
    time::{Duration, SystemTime},
};
use tempest_history::{Capture, EventKind, ProjectHistory, Retention};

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
