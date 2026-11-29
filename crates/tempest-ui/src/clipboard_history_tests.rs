use std::{cell::Cell, path::PathBuf, rc::Rc};

use gpui::{
    App, ClipboardEntry, ClipboardItem, Entity, ExternalPaths, TestAppContext, VisualTestContext,
};

use crate::{
    clipboard_history::{FixedProbe, PasteboardProbe, install, read, remove, sync, write},
    foundation::Foundation,
    input::tests::{setup, state},
    state::{actions::ActionId, scenes::Step, settings::Settings, terminal::Stream},
};

#[derive(Clone, Default)]
pub(crate) struct FakeProbe {
    pub(crate) count: Rc<Cell<i64>>,
    pub(crate) private: Rc<Cell<bool>>,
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
        self.private.get()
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

fn install_fixed(visual: &mut VisualTestContext) {
    visual.update(|_, cx| install(Box::new(FixedProbe), PathBuf::new(), None, cx));
}

fn install_fake(cx: &mut App) -> FakeProbe {
    let probe = FakeProbe::default();
    install(Box::new(probe.clone()), PathBuf::new(), None, cx);
    probe
}

#[gpui::test]
fn editor_copy_and_cut_record_entries_with_their_line_metadata(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, b"first\nsecond\nthird");
    install_fixed(&mut visual);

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
    let (_temp, _owner, mut visual) = setup(cx, b"editor text");
    install_fixed(&mut visual);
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
    install_fixed(&mut visual);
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
    let (_temp, owner, mut visual) = setup(cx, b"editor text");
    install_fixed(&mut visual);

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
    let (_temp, owner, mut visual) = setup(cx, b"editor text");
    install_fixed(&mut visual);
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
