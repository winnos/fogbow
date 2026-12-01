use std::{
    cell::Cell,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
};

use gpui::{
    App, ClipboardEntry, ClipboardItem, Entity, ExternalPaths, TestAppContext, VisualTestContext,
};

use crate::{
    clipboard_history::{
        FixedProbe, PRIVATE_PASTEBOARD_TYPES, PasteboardProbe, apply_settings, install, read,
        remove, sync, write,
    },
    foundation::Foundation,
    input::tests::{setup, state},
    state::{actions::ActionId, scenes::Step, settings::Settings, terminal::Stream},
};

#[derive(Clone, Default)]
pub(crate) struct FakeProbe {
    pub(crate) count: Rc<Cell<i64>>,
    private_type: Rc<Cell<Option<&'static str>>>,
    type_checks: Rc<Cell<usize>>,
    count_after_types: Rc<Cell<Option<i64>>>,
    // Advance the fake count immediately after its next observation.
    pub(crate) next_count: Rc<Cell<Option<i64>>>,
}

impl PasteboardProbe for FakeProbe {
    fn change_count(&self) -> Option<i64> {
        let count = self.count.get();
        if let Some(next) = self.next_count.take() {
            self.count.set(next);
        }
        Some(count)
    }

    fn private_marked(&self) -> bool {
        self.type_checks.set(self.type_checks.get() + 1);
        let private = self
            .private_type
            .get()
            .is_some_and(|kind| PRIVATE_PASTEBOARD_TYPES.contains(&kind));
        if let Some(count) = self.count_after_types.take() {
            self.count.set(count);
        }
        private
    }
}

fn assert_entries(cx: &App, expected: &[&str]) {
    let matches = read(cx, |model| {
        assert_eq!(model.len(), expected.len());
        model
            .entries()
            .map(|entry| entry.text.as_ref())
            .eq(expected.iter().copied())
    });
    assert_eq!(matches, Some(true), "clipboard history differed");
}

fn install_fixed(directory: &Path, visual: &mut VisualTestContext) {
    visual.update(|_, cx| install(Box::new(FixedProbe), directory.to_owned(), None, cx));
}

fn install_fake(cx: &mut App) -> FakeProbe {
    let probe = FakeProbe::default();
    install(Box::new(probe.clone()), PathBuf::new(), None, cx);
    probe.type_checks.set(0);
    probe
}

#[gpui::test]
fn editor_copy_and_cut_record_entries_with_their_line_metadata(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"first\nsecond\nthird");
    install_fixed(temp.path(), &mut visual);

    for (keys, expected) in [("cmd-c", "first\n"), ("down cmd-x", "second\n")] {
        visual.simulate_keystrokes(keys);
        visual.update(|_, cx| {
            let item = cx.read_from_clipboard().unwrap();
            let metadata = item.metadata().unwrap();
            let linewise: serde_json::Value = serde_json::from_str(metadata).unwrap();
            assert!(
                linewise["tempest_lines"] == 1 && linewise["text"] == expected,
                "invalid line metadata"
            );
            read(cx, |model| {
                let entry = model
                    .entries()
                    .next()
                    .expect("copy was missing from history");
                assert!(
                    entry.text.as_ref() == expected,
                    "history recorded the wrong line"
                );
                assert!(
                    entry.metadata.as_ref() == Some(metadata),
                    "history lost line metadata"
                );
            })
            .unwrap();
        });
    }

    visual.update(|_, cx| assert_entries(cx, &["second\n", "first\n"]));
    assert!(
        state(&owner, &visual).0 == "first\nthird",
        "cut did not remove the line"
    );
}

#[gpui::test]
fn text_field_copy_records_an_entry(cx: &mut TestAppContext) {
    let (temp, _owner, mut visual) = setup(cx, b"editor text");
    install_fixed(temp.path(), &mut visual);
    visual.simulate_keystrokes("cmd-f f i n d cmd-a cmd-c");
    visual.update(|_, cx| {
        assert_entries(cx, &["find"]);
        assert!(
            read(cx, |model| model
                .entries()
                .all(|entry| entry.metadata.is_none()))
            .unwrap()
        );
    });
}

#[gpui::test]
fn copy_reference_and_copy_path_record_entries(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"first\nsecond");
    let root = temp.path().canonicalize().unwrap();
    let path = root.join("a.ts");
    install_fixed(temp.path(), &mut visual);
    owner.update(&mut visual, |view, cx| {
        view.project_root = Some(root);
        cx.notify();
    });

    visual.simulate_keystrokes("down alt-shift-cmd-c");
    visual.update(|_, cx| assert_entries(cx, &["a.ts:2"]));
    for id in [ActionId::CopyPath, ActionId::CopyRelativePath] {
        visual.update(|window, cx| {
            owner.update(cx, |view, cx| {
                view.tab_menu_target = view.documents.active;
                view.run_menu_action(id, window, cx);
            });
        });
    }
    visual.update(|_, cx| assert_entries(cx, &["a.ts", &path.to_string_lossy(), "a.ts:2"]));
}

fn show_console(owner: &Entity<Foundation>, step: Step, visual: &mut VisualTestContext) {
    visual.update(|window, cx| {
        owner.update(cx, |view, cx| {
            assert!(view.arrange_run_scene(step, window, cx));
        });
    });
    visual.run_until_parked();
}

#[gpui::test]
fn terminal_and_dock_copies_record_entries(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"editor text");
    install_fixed(temp.path(), &mut visual);

    let mut expected = Vec::new();
    for (step, sample) in [
        (Step::DockTerminal, "terminal selection"),
        (Step::RunRunning, "run output"),
    ] {
        show_console(&owner, step, &mut visual);
        let selected = owner.update(&mut visual, |view, cx| {
            let grid = if step == Step::DockTerminal {
                let panel = view.terminal.as_ref().unwrap().read(cx);
                &panel.sessions[panel.active].grid
            } else {
                let run = view.runs.model.current().unwrap();
                &view.runs.consoles[&run.id].grid
            };
            let selected = {
                let mut emulator = grid.emulator.lock();
                emulator.reset();
                emulator.advance(Stream::Stdout, sample.as_bytes());
                emulator.start_selection(0, 0, false);
                emulator.extend_selection(0, sample.len() - 1, true);
                emulator.selected_text().unwrap()
            };
            cx.notify();
            selected
        });
        assert!(
            selected == sample,
            "fixture did not select the console text"
        );
        visual.run_until_parked();
        visual.simulate_keystrokes("cmd-c");
        expected.insert(0, sample);
        visual.update(|_, cx| assert_entries(cx, &expected));
    }
}

#[gpui::test]
fn a_tempest_copy_is_not_counted_again_by_the_next_sync(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let probe = install_fake(cx);
        probe.next_count.set(Some(1));
        write(ClipboardItem::new_string("copy".into()), cx);
        assert_eq!(probe.count.get(), 1);
        assert!(!sync(cx), "the copy was imported during sync");
        assert_entries(cx, &["copy"]);
    });
}

#[gpui::test]
fn without_the_store_installed_copy_still_reaches_the_clipboard(cx: &mut TestAppContext) {
    let (_temp, _owner, mut visual) = setup(cx, b"editor text");
    visual.simulate_keystrokes("cmd-a cmd-c");
    visual.update(|_, cx| {
        let item = cx.read_from_clipboard().unwrap();
        assert!(
            item.text().as_deref() == Some("editor text"),
            "the system copy was lost"
        );
        remove(&[0], cx);
        assert!(read(cx, |_| ()).is_none());
    });
}

#[gpui::test]
fn lowering_the_size_setting_trims_the_history(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"editor text");
    install_fixed(temp.path(), &mut visual);
    visual.update(|_, cx| {
        for sample in ["first", "second"] {
            write(ClipboardItem::new_string(sample.into()), cx);
        }
        assert_entries(cx, &["second", "first"]);
        owner.update(cx, |view, cx| {
            let settings = crate::state::settings::load(
                &Settings::default(),
                Some(r#"{"clipboard.history.size":1}"#),
            );
            view.apply_settings(settings, cx);
        });
        assert_entries(cx, &["second"]);
    });
}

#[gpui::test]
fn the_write_funnel_captures_the_previous_pasteboard_change(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let probe = install_fake(cx);
        cx.write_to_clipboard(ClipboardItem::new_string("outside copy".into()));
        probe.count.set(1);
        write(ClipboardItem::new_string("editor copy".into()), cx);
        assert_entries(cx, &["editor copy", "outside copy"]);
    });
}

#[gpui::test]
fn a_file_list_from_the_pasteboard_is_not_text(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let probe = install_fake(cx);
        let paths = ExternalPaths([PathBuf::from("a.ts")].into_iter().collect());
        cx.write_to_clipboard(ClipboardEntry::ExternalPaths(paths).into());
        probe.count.set(1);
        assert!(!sync(cx));
        assert_entries(cx, &[]);
    });
}

#[gpui::test]
fn terminal_paste_records_the_outside_change(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"editor text");
    show_console(&owner, Step::DockTerminal, &mut visual);
    visual.update(|_, cx| {
        let probe = install_fake(cx);
        cx.write_to_clipboard(ClipboardItem::new_string("outside copy".into()));
        probe.count.set(1);
    });
    visual.simulate_keystrokes("cmd-v");
    visual.update(|_, cx| assert_entries(cx, &["outside copy"]));
}

#[gpui::test]
fn a_copy_made_elsewhere_appears_after_the_window_becomes_active(cx: &mut TestAppContext) {
    let (_temp, _owner, mut visual) = setup(cx, b"");
    visual.update(|window, _| window.activate_window());
    visual.run_until_parked();
    visual.deactivate_window();
    let probe = visual.update(|window, cx| {
        assert!(!window.is_window_active());
        let probe = install_fake(cx);
        cx.write_to_clipboard(ClipboardItem::new_string("outside copy".into()));
        probe.count.set(1);
        assert_entries(cx, &[]);
        probe
    });
    visual.update(|window, _| window.activate_window());
    visual.run_until_parked();
    visual.update(|window, cx| {
        assert!(window.is_window_active());
        assert_entries(cx, &["outside copy"]);
        assert_eq!(probe.type_checks.get(), 1);
    });
}

#[gpui::test]
fn a_copy_made_elsewhere_is_recorded_before_tempest_overwrites_the_clipboard(
    cx: &mut TestAppContext,
) {
    let (_temp, _owner, mut visual) = setup(cx, b"editor copy");
    visual.update(|_, cx| {
        let probe = install_fake(cx);
        cx.write_to_clipboard(ClipboardItem::new_string("outside copy".into()));
        probe.count.set(1);
    });
    visual.simulate_keystrokes("cmd-a cmd-c");
    visual.update(|_, cx| assert_entries(cx, &["editor copy", "outside copy"]));
}

#[gpui::test]
fn a_paste_records_the_outside_text_it_pastes(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"");
    visual.update(|_, cx| {
        let probe = install_fake(cx);
        cx.write_to_clipboard(ClipboardItem::new_string("outside copy".into()));
        probe.count.set(1);
    });
    visual.simulate_keystrokes("cmd-v");
    assert!(state(&owner, &visual).0 == "outside copy", "paste differed");
    visual.update(|_, cx| assert_entries(cx, &["outside copy"]));
}

#[gpui::test]
fn concealed_and_transient_changes_are_skipped_and_not_retried(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let probe = install_fake(cx);
        for (count, kind) in [
            (1, "org.nspasteboard.ConcealedType"),
            (2, "org.nspasteboard.TransientType"),
        ] {
            probe.private_type.set(Some(kind));
            probe.count.set(count);
            cx.write_to_clipboard(ClipboardItem::new_string("private fixture".into()));
            assert!(!sync(cx));
            probe.private_type.set(None);
            assert!(!sync(cx));
            assert_eq!(probe.type_checks.get(), count as usize);
            assert_entries(cx, &[]);
        }
    });
}

#[gpui::test]
fn an_unchanged_count_reads_nothing(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let probe = install_fake(cx);
        cx.write_to_clipboard(ClipboardItem::new_string("unchanged".into()));
        assert!(!sync(cx));
        assert_eq!(probe.type_checks.get(), 0);
        assert_entries(cx, &[]);
    });
}

#[gpui::test]
fn a_sync_with_the_fixed_probe_never_adds_an_entry(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        cx.write_to_clipboard(ClipboardItem::new_string("outside copy".into()));
        install(Box::new(FixedProbe), directory.path().to_owned(), None, cx);
        assert_entries(cx, &[]);
        assert!(!sync(cx));
        assert_entries(cx, &[]);
    });
}

#[gpui::test]
fn a_change_between_the_type_check_and_the_read_is_not_recorded(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let probe = install_fake(cx);
        probe.count.set(1);
        probe.count_after_types.set(Some(2));
        cx.write_to_clipboard(ClipboardItem::new_string("changed fixture".into()));
        assert!(!sync(cx), "recorded data from a changed pasteboard");
        assert_entries(cx, &[]);
        assert_eq!(probe.type_checks.get(), 1);

        // The last acknowledged count is still the installation baseline.
        probe.count.set(0);
        assert!(!sync(cx), "the previously acknowledged count was lost");
        assert_eq!(probe.type_checks.get(), 1);

        probe.count.set(2);
        cx.write_to_clipboard(ClipboardItem::new_string("stable fixture".into()));
        assert!(sync(cx), "the new count was already acknowledged");
        assert_entries(cx, &["stable fixture"]);
    });
}

fn persistent_settings() -> Settings {
    Settings {
        clipboard_history_persist: true,
        ..Settings::default()
    }
}

fn install_at(directory: &Path, settings: &Settings, cx: &mut App) {
    install(
        Box::new(FixedProbe),
        directory.to_owned(),
        Some(settings),
        cx,
    );
}

#[gpui::test]
fn nothing_is_written_while_persistence_is_off(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        install_at(directory.path(), &Settings::default(), cx);
        write(ClipboardItem::new_string("memory fixture".into()), cx);
        assert_entries(cx, &["memory fixture"]);
    });
    cx.run_until_parked();
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
}

#[gpui::test]
fn turning_persistence_on_writes_the_history_and_off_deletes_the_file(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("clipboard-history.json");
    cx.update(|cx| {
        install_at(directory.path(), &Settings::default(), cx);
        write(ClipboardItem::new_string("memory fixture".into()), cx);
        apply_settings(&persistent_settings(), cx);
    });
    cx.run_until_parked();
    assert!(path.is_file(), "enabling persistence did not write history");

    cx.update(|cx| {
        apply_settings(&Settings::default(), cx);
        assert_entries(cx, &["memory fixture"]);
    });
    cx.run_until_parked();
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
}

#[gpui::test]
fn a_new_launch_restores_the_saved_history_when_persistence_is_on(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        directory.path().join("clipboard-history.json"),
        r#"{"version":1,"entries":[{"text":"newer fixture","metadata":"linewise"},{"text":"older fixture","metadata":null}]}"#,
    )
    .unwrap();
    cx.update(|cx| {
        install_at(directory.path(), &persistent_settings(), cx);
        assert_entries(cx, &["newer fixture", "older fixture"]);
        assert!(
            read(cx, |model| model
                .entries()
                .next()
                .unwrap()
                .metadata
                .as_deref()
                == Some("linewise"))
            .unwrap(),
            "saved metadata was not restored"
        );
    });
}

#[gpui::test]
fn turning_persistence_off_while_a_save_is_running_leaves_no_file(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, b"");
    let directory = temp.path().join("support");
    let store = visual.update(|_, cx| {
        install_at(&directory, &persistent_settings(), cx);
        write(ClipboardItem::new_string("in-flight fixture".into()), cx);
        crate::clipboard_history::store(cx)
    });
    store
        .flush_with(|| {
            assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
            owner.update(&mut visual, |view, cx| {
                view.apply_settings(Ok(Settings::default()), cx);
            });
        })
        .unwrap();
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 0);
    visual.run_until_parked();
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 0);
}

#[gpui::test]
fn quitting_flushes_a_save_that_has_not_started(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("clipboard-history.json");
    cx.update(|cx| {
        install_at(directory.path(), &persistent_settings(), cx);
        for text in ["first quit fixture", "last quit fixture"] {
            write(ClipboardItem::new_string(text.into()), cx);
        }
    });
    assert!(!path.exists());
    cx.quit();
    assert!(path.is_file(), "quitting did not flush the pending save");
    let saved = crate::state::clipboard_store::load(directory.path()).unwrap();
    assert!(
        saved
            .iter()
            .map(|entry| entry.0.as_str())
            .eq(["last quit fixture", "first quit fixture",]),
        "quit did not flush the latest snapshot"
    );
}

#[gpui::test]
fn writing_the_history_file_does_not_reload_settings(cx: &mut TestAppContext) {
    use std::{
        sync::mpsc::{self, TryRecvError},
        time::{Duration, Instant},
    };
    use tempest_project::watch::{ConfigFile, ConfigWatcher};

    let directory = tempfile::tempdir().unwrap();
    fs::write(
        directory.path().join("settings.json"),
        r#"{"clipboard.history.persist":true}"#,
    )
    .unwrap();
    let (reloaded, reloads) = mpsc::channel();
    let (polled, polls) = mpsc::channel();
    let _watcher = ConfigWatcher::with_identity_poll(
        directory.path(),
        move |result| {
            let _ = reloaded.send(result);
        },
        move |_| {
            let _ = polled.send(Instant::now());
        },
    )
    .unwrap();
    let timeout = Duration::from_secs(30);
    assert!(
        reloads
            .recv_timeout(timeout)
            .unwrap()
            .unwrap()
            .contains(&ConfigFile::Settings)
    );
    cx.update(|cx| {
        let settings = crate::foundation::read_settings(directory.path()).unwrap();
        install_at(directory.path(), &settings, cx);
        write(ClipboardItem::new_string("watch fixture".into()), cx);
    });
    cx.run_until_parked();
    assert!(directory.path().join("clipboard-history.json").is_file());
    let written = Instant::now();
    // Wait for the poll fallback to see the file and for its debounce window
    // to elapse. The test does not depend on a native event being delivered.
    for _ in 0..2 {
        while polls.recv_timeout(timeout).unwrap() < written {}
    }
    assert!(
        matches!(reloads.try_recv(), Err(TryRecvError::Empty)),
        "writing history prompted a settings reload"
    );
}

fn newest_metadata(cx: &App) -> Option<serde_json::Value> {
    read(cx, |model| {
        model
            .entries()
            .next()
            .unwrap()
            .metadata
            .as_deref()
            .map(|metadata| serde_json::from_str(metadata).unwrap())
    })
    .unwrap()
}

#[gpui::test]
fn a_selection_cut_and_a_multi_caret_whole_line_copy_record_their_own_line_metadata(
    cx: &mut TestAppContext,
) {
    let (temp, owner, mut visual) = setup(cx, b"alpha\nbeta\ngamma\n");
    install_fixed(temp.path(), &mut visual);
    owner.update(&mut visual, |view, cx| {
        view.select_at(0, false, false, cx);
        view.select_at(5, true, false, cx);
    });
    visual.simulate_keystrokes("cmd-x");
    visual.update(|_, cx| {
        assert_entries(cx, &["alpha"]);
        assert!(
            newest_metadata(cx).is_none(),
            "a selection cut was recorded as whole lines"
        );
    });
    assert!(
        state(&owner, &visual).0 == "\nbeta\ngamma\n",
        "cut did not remove the selection"
    );
    owner.update(&mut visual, |view, cx| {
        let id = view.documents.active.unwrap();
        view.documents.get_mut(id).unwrap().selections = tempest_text::SelectionSet {
            selections: vec![
                tempest_text::Selection::caret(7),
                tempest_text::Selection::caret(1),
            ],
        };
        cx.notify();
    });
    visual.simulate_keystrokes("cmd-c");
    visual.update(|_, cx| {
        assert_entries(cx, &["beta\ngamma\n", "alpha"]);
        let metadata = newest_metadata(cx).expect("whole-line copy lost its metadata");
        assert!(
            metadata["tempest_lines"] == 2 && metadata["text"] == "beta\ngamma\n",
            "whole-line metadata did not describe both lines"
        );
    });
}

#[gpui::test]
fn a_default_launch_writes_no_history_file_through_copy_cut_paste_and_quit(
    cx: &mut TestAppContext,
) {
    let (temp, owner, mut visual) = setup(cx, b"first\nsecond\n");
    let unreadable = tempfile::tempdir().unwrap();
    let defaults = tempfile::tempdir().unwrap();
    let loaded = crate::state::settings::load(&Settings::default(), Some("{}")).unwrap();
    assert!(!loaded.clipboard_history_persist);
    // The app installs the history with the parsed settings, or with none when
    // the settings file cannot be read.
    for (directory, settings) in [(&unreadable, None), (&defaults, Some(&loaded))] {
        visual.update(|_, cx| {
            install(
                Box::new(FakeProbe::default()),
                directory.path().to_owned(),
                settings,
                cx,
            )
        });
        visual.simulate_keystrokes("cmd-up cmd-c down cmd-x");
        visual.simulate_keystrokes("shift-cmd-v down enter");
        visual.run_until_parked();
        assert_eq!(
            fs::read_dir(directory.path()).unwrap().count(),
            0,
            "memory-only history wrote a file"
        );
        owner.update(&mut visual, |view, cx| {
            view.apply_settings(
                crate::state::settings::load(&Settings::default(), Some("{}")),
                cx,
            );
        });
        visual.run_until_parked();
        visual.update(|_, cx| {
            assert!(read(cx, |model| model.len()).unwrap() >= 1);
        });
    }
    cx.quit();
    for directory in [&unreadable, &defaults] {
        assert_eq!(
            fs::read_dir(directory.path()).unwrap().count(),
            0,
            "memory-only history wrote a file"
        );
    }
    let project: Vec<_> = fs::read_dir(temp.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(project, [std::ffi::OsString::from("a.ts")]);
}

fn saved_history_fixture(directory: &Path) -> PathBuf {
    let path = directory.join("clipboard-history.json");
    fs::write(
        &path,
        r#"{"version":1,"entries":[{"text":"previous copy","metadata":null},{"text":"older copy","metadata":null}]}"#,
    )
    .unwrap();
    path
}

#[gpui::test]
fn startup_with_persistence_off_deletes_an_old_snapshot(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let path = saved_history_fixture(directory.path());
    cx.update(|cx| {
        install_at(directory.path(), &Settings::default(), cx);
        assert_entries(cx, &[]);
    });
    cx.run_until_parked();
    assert!(!path.exists(), "startup left the old history on disk");
}

#[gpui::test]
fn startup_with_invalid_settings_restores_history_when_first_valid_settings_enable_it(
    cx: &mut TestAppContext,
) {
    let directory = tempfile::tempdir().unwrap();
    let path = saved_history_fixture(directory.path());
    let contents = fs::read(&path).unwrap();
    let invalid = crate::state::settings::load(&Settings::default(), Some("{"));
    assert!(invalid.is_err());
    cx.update(|cx| {
        install(
            Box::new(FixedProbe),
            directory.path().to_owned(),
            invalid.as_ref().ok(),
            cx,
        );
        assert_entries(cx, &[]);
        write(ClipboardItem::new_string("older copy".into()), cx);
        write(ClipboardItem::new_string("session copy".into()), cx);
    });
    cx.run_until_parked();
    assert!(
        fs::read(&path).unwrap() == contents,
        "startup changed the snapshot"
    );

    cx.update(|cx| {
        let id = read(cx, |model| model.entries().next().unwrap().id).unwrap();
        apply_settings(&persistent_settings(), cx);
        assert_entries(cx, &["session copy", "older copy", "previous copy"]);
        assert_eq!(
            read(cx, |model| model.entries().next().unwrap().id),
            Some(id)
        );
    });
    cx.run_until_parked();
    let saved = crate::state::clipboard_store::load(directory.path()).unwrap();
    assert!(
        saved.iter().map(|(text, _)| text.as_str()).eq([
            "session copy",
            "older copy",
            "previous copy"
        ]),
        "saved snapshot missed session or restored entries"
    );
}

#[gpui::test]
fn startup_with_invalid_settings_deletes_history_when_first_valid_settings_disable_it(
    cx: &mut TestAppContext,
) {
    let directory = tempfile::tempdir().unwrap();
    let path = saved_history_fixture(directory.path());
    let invalid = crate::state::settings::load(&Settings::default(), Some("{"));
    assert!(invalid.is_err());
    cx.update(|cx| {
        install(
            Box::new(FixedProbe),
            directory.path().to_owned(),
            invalid.as_ref().ok(),
            cx,
        );
        assert_entries(cx, &[]);
    });
    cx.run_until_parked();
    assert!(
        path.is_file(),
        "startup removed a snapshot before settings parsed"
    );

    cx.update(|cx| apply_settings(&Settings::default(), cx));
    cx.run_until_parked();
    assert!(
        !path.exists(),
        "the first valid settings left history on disk"
    );
}

#[gpui::test]
fn startup_imports_the_existing_pasteboard_text_once(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        let probe = FakeProbe::default();
        probe.count.set(10);
        cx.write_to_clipboard(ClipboardItem::new_string("before launch".into()));
        install(
            Box::new(probe.clone()),
            directory.path().to_owned(),
            None,
            cx,
        );
        assert_entries(cx, &["before launch"]);
        assert!(!sync(cx));
        assert_eq!(probe.type_checks.get(), 1);
    });
}

#[gpui::test]
fn startup_does_not_import_concealed_or_transient_text(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        for kind in PRIVATE_PASTEBOARD_TYPES {
            let probe = FakeProbe::default();
            probe.private_type.set(Some(kind));
            cx.write_to_clipboard(ClipboardItem::new_string("private fixture".into()));
            install(
                Box::new(probe.clone()),
                directory.path().to_owned(),
                None,
                cx,
            );
            probe.private_type.set(None);
            assert!(!sync(cx));
            assert_entries(cx, &[]);
            assert_eq!(probe.type_checks.get(), 1);
        }
    });
}

#[gpui::test]
fn startup_rechecks_the_count_after_reading_the_pasteboard(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        let probe = FakeProbe::default();
        probe.count_after_types.set(Some(1));
        cx.write_to_clipboard(ClipboardItem::new_string("changing fixture".into()));
        install(
            Box::new(probe.clone()),
            directory.path().to_owned(),
            None,
            cx,
        );
        assert_entries(cx, &[]);
        assert_eq!(probe.type_checks.get(), 1);
        cx.write_to_clipboard(ClipboardItem::new_string("stable fixture".into()));
        assert!(sync(cx));
        assert_entries(cx, &["stable fixture"]);
    });
}
