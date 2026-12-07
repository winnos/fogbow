use super::{Foundation, read_keymap, read_settings};
use crate::{
    actions,
    state::{actions::ActionId, keymap::Keymap, theme::Appearance},
    theme_adapter::ThemeAdapter,
};
use gpui::{Entity, TestAppContext, VisualTestContext};
use std::{
    path::Path,
    time::{Duration, Instant},
};

#[test]
fn ask_agent_about_selection_appends_its_shortcut() {
    let keymap = Keymap::default();
    let last = keymap.bindings.last().unwrap();
    assert_eq!(last.action, ActionId::AskAgentAboutSelection);
    assert_eq!(last.keystroke(), "ctrl-cmd-a");
    assert_eq!(
        keymap
            .bindings
            .iter()
            .filter(|binding| binding.keystroke() == "ctrl-cmd-a")
            .count(),
        1
    );
}

#[test]
fn agents_settings_can_be_bound_by_the_user() {
    let keymap = Keymap::default();
    assert!(
        keymap
            .effective_shortcut(ActionId::AgentsSettings)
            .is_none()
    );
    let custom = crate::state::keymap::load(
        &keymap,
        Some(r#"[{"key":"ctrl-cmd-a","action":"AgentsSettings"}]"#),
    )
    .unwrap();
    assert_eq!(
        custom
            .effective_shortcut(ActionId::AgentsSettings)
            .unwrap()
            .keystroke(),
        "ctrl-cmd-a"
    );
}

fn setup(
    cx: &mut TestAppContext,
    source: Option<&str>,
) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    setup_window(cx, source, false)
}

fn setup_window(
    cx: &mut TestAppContext,
    source: Option<&str>,
    watched: bool,
) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    cx.executor().allow_parking();
    let directory = tempfile::Builder::new()
        .tempdir_in(std::env::temp_dir().canonicalize().unwrap())
        .unwrap();
    if let Some(source) = source {
        std::fs::write(directory.path().join("keymap.json"), source).unwrap();
    }
    std::fs::write(directory.path().join("a.ts"), "original").unwrap();
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_global(ThemeAdapter::new(Appearance::Dark));
        crate::theme_adapter::register_fonts(cx);
        let keymap = if watched {
            // Only the watcher's initial snapshot installs the fixture binding.
            Ok(Keymap::default())
        } else {
            read_keymap(directory.path())
        };
        actions::install_keymap(keymap, |_| {}, cx);
    });
    let window = cx.add_window(|window, cx| {
        let settings = read_settings(directory.path());
        let mut view = if watched {
            Foundation::with_settings(window, cx, directory.path().into(), settings)
        } else {
            let mut view = Foundation::new(window, cx);
            view.config_directory = Some(directory.path().into());
            view.config_comment_paths = Some(tempest_syntax::CommentConfigPaths::resolve(
                directory.path(),
            ));
            view.keymap_error = actions::keymap_error(cx);
            view.apply_configuration((Some(settings), None, None), cx);
            view
        };
        view.project_root = Some(directory.path().into());
        view.open_document(directory.path().join("a.ts"), cx);
        view.focus_editor(window, cx);
        view
    });
    let owner = window.root(cx).unwrap();
    cx.run_until_parked();
    (
        directory,
        owner,
        VisualTestContext::from_window(window.into(), cx),
    )
}

fn wait(
    owner: &Entity<Foundation>,
    v: &mut VisualTestContext,
    timeout: Duration,
    ready: impl Fn(&Foundation, &gpui::App) -> bool,
) {
    let (sender, receiver) = std::sync::mpsc::channel();
    let observed = owner.clone();
    let _subscription = owner.update(v, |_, cx| {
        cx.observe(&observed, move |_, _, _| {
            let _ = sender.send(());
        })
    });
    let deadline = Instant::now() + timeout;
    loop {
        v.run_until_parked();
        if owner.read_with(v, |view, cx| ready(view, cx)) {
            return;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "keymap reload did not reach the expected state"
        );
        let _ = receiver.recv_timeout(remaining.min(Duration::from_millis(10)));
    }
}

fn apply_keymap_from_disk(directory: &Path, owner: &Entity<Foundation>, v: &mut VisualTestContext) {
    owner.update(v, |view, cx| {
        view.apply_configuration((None, Some(read_keymap(directory)), None), cx);
    });
    v.run_until_parked();
}

#[gpui::test]
#[ignore = "waits for native watcher registration, which can stall on a loaded host; run scripts/test-native-watch.sh"]
fn user_binding_runs_its_action(cx: &mut TestAppContext) {
    let (directory, owner, mut v) = setup_window(
        cx,
        Some(r#"[{"key":"cmd-j","action":"CommandPalette"}]"#),
        true,
    );
    let shortcut_is = |expected| {
        move |_: &Foundation, cx: &gpui::App| {
            actions::effective_keymap(cx)
                .effective_shortcut(ActionId::CommandPalette)
                .unwrap()
                .keystroke()
                == expected
        }
    };
    wait(
        &owner,
        &mut v,
        Duration::from_secs(30),
        shortcut_is("cmd-j"),
    );
    v.simulate_keystrokes("cmd-j");
    owner.read_with(&v, |view, _| assert!(view.popup.is_some()));
    v.simulate_keystrokes("escape");
    std::fs::write(
        directory.path().join("keymap.json"),
        r#"[{"key":"cmd-k","action":"CommandPalette"}]"#,
    )
    .unwrap();
    wait(&owner, &mut v, Duration::from_secs(5), shortcut_is("cmd-k"));
    v.simulate_keystrokes("cmd-j");
    owner.read_with(&v, |view, _| assert!(view.popup.is_none()));
    v.simulate_keystrokes("cmd-k");
    owner.read_with(&v, |view, _| assert!(view.popup.is_some()));
}

#[gpui::test]
fn null_unbinds_cmd_p_so_quick_open_does_not_open(cx: &mut TestAppContext) {
    let (_directory, owner, mut v) = setup(cx, Some(r#"[{"key":"cmd-p","action":null}]"#));
    v.simulate_keystrokes("cmd-p");
    owner.read_with(&v, |view, _| assert!(view.popup.is_none()));
    v.update(|_, cx| {
        actions::reload_keymap(Ok(Keymap::default()), cx).unwrap();
    });
    v.run_until_parked();
    v.simulate_keystrokes("cmd-p");
    owner.read_with(&v, |view, _| {
        assert!(
            view.popup.is_some(),
            "without the null entry the control opens"
        )
    });
}

#[gpui::test]
fn invalid_keymap_keeps_previous_bindings_and_shows_the_error(cx: &mut TestAppContext) {
    let (directory, owner, mut v) =
        setup(cx, Some(r#"[{"key":"cmd-j","action":"CommandPalette"}]"#));
    let before = v.read(|cx| actions::effective_keymap(cx).into_owned());
    std::fs::write(
        directory.path().join("keymap.json"),
        "[\n{\"key\":\"cmd-j\",\"action\":null},\n{\"key\":\"cmd-p\",\"action\":\"Unknown\"}]",
    )
    .unwrap();
    apply_keymap_from_disk(directory.path(), &owner, &mut v);
    owner.read_with(&v, |view, _| assert!(view.keymap_error.is_some()));
    assert_eq!(
        v.read(|cx| actions::effective_keymap(cx).into_owned()),
        before
    );
    assert!(
        v.debug_bounds("config-error-location:keymap.json:3:25")
            .is_some()
    );
    v.simulate_keystrokes("cmd-j");
    owner.read_with(&v, |view, _| assert!(view.popup.is_some()));
}

#[gpui::test]
fn key_rejected_by_the_toolkit_keeps_previous_bindings(cx: &mut TestAppContext) {
    let (_directory, _owner, mut v) =
        setup(cx, Some(r#"[{"key":"cmd-j","action":"CommandPalette"}]"#));
    v.update(|_, cx| {
        let before = actions::effective_keymap(cx).into_owned();
        let bindings = format!(
            "{:?}",
            cx.key_bindings().borrow().bindings().collect::<Vec<_>>()
        );
        // The pure parser is stricter today. Exercise final toolkit validation with
        // a candidate containing a spelling the toolkit itself rejects.
        let mut candidate = before.clone();
        let binding = candidate.bindings.last_mut().unwrap();
        binding.keystrokes[0].key = "bad-key".into();
        let error = actions::reload_keymap(Ok(candidate), cx).unwrap_err();
        assert_eq!(error.file, "keymap.json");
        assert_eq!(actions::effective_keymap(cx).as_ref(), &before);
        assert_eq!(
            format!(
                "{:?}",
                cx.key_bindings().borrow().bindings().collect::<Vec<_>>()
            ),
            bindings
        );
        assert_eq!(actions::keymap_error(cx), Some(error));
    });
}

#[gpui::test]
fn deleting_keymap_json_restores_default_bindings(cx: &mut TestAppContext) {
    let (directory, owner, mut v) = setup(cx, Some(r#"[{"key":"cmd-p","action":null}]"#));
    v.simulate_keystrokes("cmd-p");
    owner.read_with(&v, |view, _| assert!(view.popup.is_none()));
    std::fs::remove_file(directory.path().join("keymap.json")).unwrap();
    apply_keymap_from_disk(directory.path(), &owner, &mut v);
    v.read(|cx| {
        assert_eq!(actions::effective_keymap(cx).as_ref(), &Keymap::default());
    });
    v.simulate_keystrokes("cmd-p");
    owner.read_with(&v, |view, _| {
        assert!(view.popup.is_some() && view.keymap_error.is_none())
    });
}

#[gpui::test]
fn chord_prefix_does_not_swallow_the_next_typed_character(cx: &mut TestAppContext) {
    let (_directory, owner, mut v) = setup(cx, Some(r#"[{"key":"cmd-k cmd-s","action":"Save"}]"#));
    v.simulate_keystrokes("cmd-k x");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .to_string(),
            "xoriginal"
        )
    });
}

#[gpui::test]
fn keyboard_shortcuts_creates_a_commented_file_and_opens_it(cx: &mut TestAppContext) {
    let (directory, owner, mut v) = setup(cx, None);
    v.update(|window, cx| window.dispatch_action(Box::new(actions::KeyboardShortcuts), cx));
    wait(&owner, &mut v, Duration::from_secs(5), |view, _| {
        view.documents
            .active()
            .is_some_and(|doc| doc.path.file_name().unwrap() == "keymap.json")
    });
    let source = std::fs::read_to_string(directory.path().join("keymap.json")).unwrap();
    assert!(source.starts_with("//"));
    assert_eq!(
        crate::state::keymap::load(&Default::default(), Some(&source)).unwrap(),
        Keymap::default()
    );
}

#[gpui::test]
fn menu_tooltip_and_palette_show_the_effective_shortcut(cx: &mut TestAppContext) {
    let (_directory, owner, mut v) = setup(
        cx,
        Some(r#"[{"key":"cmd-j","action":"Copy"},{"key":"cmd-u","action":"Settings"}]"#),
    );
    owner.update(&mut v, |view, cx| {
        view.tooltips = crate::tooltip::TooltipHost::new(0.);
        cx.notify();
    });
    v.run_until_parked();
    owner.update(&mut v, |view, cx| {
        view.hover_tooltip(Some("toolbar-settings"), cx)
    });
    v.executor().advance_clock(Duration::from_secs(1));
    v.run_until_parked();
    assert!(v.debug_bounds("tooltip-shortcut-(⌘U)").is_some());
    assert!(v.debug_bounds("tooltip-shortcut-(⌘,)").is_none());
    owner.update(&mut v, |view, cx| {
        view.request_editor_menu(
            0,
            gpui::point(
                crate::theme_adapter::length(100.),
                crate::theme_adapter::length(100.),
            ),
            cx,
        )
    });
    v.run_until_parked();
    assert!(v.debug_bounds("menu-shortcut-⌘J").is_some());
    assert!(v.debug_bounds("menu-shortcut-⌘C").is_none());
    v.simulate_keystrokes("escape");
    v.executor().advance_clock(Duration::from_secs(1));
    v.simulate_keystrokes("cmd-shift-p");
    v.run_until_parked();
    v.simulate_input(ActionId::Copy.spec().title);
    v.run_until_parked();
    assert!(v.debug_bounds("picker-shortcut-⌘J").is_some());
    assert!(v.debug_bounds("picker-shortcut-⌘C").is_none());
}

#[gpui::test]
fn rebinding_cmd_s_to_the_palette_opens_it_and_no_longer_saves(cx: &mut TestAppContext) {
    let (directory, owner, mut v) =
        setup(cx, Some(r#"[{"key":"cmd-s","action":"CommandPalette"}]"#));
    v.simulate_keystrokes("x cmd-s");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert!(view.popup.is_some());
        assert!(view.documents.active().unwrap().dirty);
    });
    assert_eq!(
        std::fs::read_to_string(directory.path().join("a.ts")).unwrap(),
        "original"
    );
}

#[gpui::test]
fn plus_separated_key_in_keymap_json_is_reported(cx: &mut TestAppContext) {
    let (_directory, owner, _v) = setup(cx, Some(r#"[{"key":"cmd+j","action":"CommandPalette"}]"#));
    owner.read_with(cx, |view, _| {
        assert!(
            view.keymap_error.is_some(),
            "a VS Code spelling must not be accepted silently"
        )
    });
}

#[gpui::test]
fn when_both_files_are_invalid_only_the_settings_error_shows(cx: &mut TestAppContext) {
    let (directory, owner, mut v) = setup(cx, Some("[{\"key\":\"cmd-j\",\"action\":\"Nope\"}]"));
    let keymap: &'static str = owner.read_with(&v, |view, _| {
        let error = view.keymap_error.as_ref().unwrap();
        format!(
            "config-error-location:keymap.json:{}:{}",
            error.line, error.column
        )
        .leak()
    });
    assert!(v.debug_bounds(keymap).is_some());
    std::fs::write(
        directory.path().join("settings.json"),
        "{\n\"unknown\": 1\n}",
    )
    .unwrap();
    owner.update(&mut v, |view, cx| {
        view.apply_configuration((Some(read_settings(directory.path())), None, None), cx);
    });
    v.run_until_parked();
    assert!(
        v.debug_bounds("config-error-location:settings.json:2:1")
            .is_some()
    );
    assert!(v.debug_bounds(keymap).is_none());
    std::fs::write(directory.path().join("settings.json"), "{}").unwrap();
    owner.update(&mut v, |view, cx| {
        view.apply_configuration((Some(read_settings(directory.path())), None, None), cx);
    });
    v.run_until_parked();
    owner.read_with(&v, |view, _| assert!(view.settings_error.is_none()));
    assert!(
        v.debug_bounds(keymap).is_some(),
        "the keymap error surfaces once settings are fixed"
    );
}

#[gpui::test]
fn unknown_key_rejects_reload_and_keeps_previous_shortcut(cx: &mut TestAppContext) {
    let (directory, owner, mut v) =
        setup(cx, Some(r#"[{"key":"cmd-j","action":"CommandPalette"}]"#));
    let before = v.read(|cx| actions::effective_keymap(cx).into_owned());
    std::fs::write(
        directory.path().join("keymap.json"),
        "[\n{\"key\":\"cmd-j\",\"action\":null},\n{\"key\":\"cmd-notakey\",\"action\":\"Save\"}]",
    )
    .unwrap();
    apply_keymap_from_disk(directory.path(), &owner, &mut v);
    owner.read_with(&v, |view, _| assert!(view.keymap_error.is_some()));
    assert_eq!(
        v.read(|cx| actions::effective_keymap(cx).into_owned()),
        before
    );
    assert!(
        v.debug_bounds("config-error-location:keymap.json:3:8")
            .is_some()
    );
    v.simulate_keystrokes("cmd-j");
    owner.read_with(&v, |view, _| assert!(view.popup.is_some()));
}

#[gpui::test]
fn watcher_setup_failure_remains_visible_in_the_status_bar(cx: &mut TestAppContext) {
    let (directory, owner, mut v) = setup(cx, None);
    let path = directory.path().join("not-a-directory");
    std::fs::write(&path, "occupied").unwrap();
    owner.update(&mut v, |view, cx| {
        view.config_directory = Some(path);
        view.watch_settings(cx);
    });
    wait(&owner, &mut v, Duration::from_secs(30), |view, _| {
        view.settings_error
            .as_ref()
            .is_some_and(|error| error.message.contains("Could not watch configuration"))
    });
    assert!(
        v.debug_bounds("config-error-location:settings.json:1:1")
            .is_some()
    );
    v.simulate_keystrokes("x");
    owner.read_with(&v, |view, _| {
        assert!(view.documents.active().unwrap().dirty);
        assert!(view.settings_error.is_some());
    });
}

#[gpui::test]
fn cmd_n_generates_in_the_editor_and_creates_a_file_in_other_regions(cx: &mut TestAppContext) {
    use crate::{
        refactor_test_support::Workbench,
        state::{dock::ToolWindowId, focus::FocusRegion, scenes::Step},
    };

    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let file = work.write("account.ts", "class Account { private _name = ''; }\n");
    work.open(&file);
    work.until("project tree did not open", |work| {
        work.read(|view, _| view.project.is_some())
    });

    for (region, terminal) in [
        (FocusRegion::Tree, false),
        (FocusRegion::Dock, false),
        (FocusRegion::Dock, true),
        (FocusRegion::Find, false),
    ] {
        work.update(|view, window, cx| view.focus_editor(window, cx));
        match (region, terminal) {
            (FocusRegion::Tree, _) => work.update(|view, window, cx| {
                view.focus_region(region, window, cx);
            }),
            (FocusRegion::Dock, false) => work.update(|view, window, cx| {
                view.show_tool_window(ToolWindowId::Run, window, cx);
            }),
            (FocusRegion::Dock, true) => work.update(|view, window, cx| {
                assert!(view.arrange_run_scene(Step::DockTerminal, window, cx));
            }),
            (FocusRegion::Find, _) => work.keys("cmd-f"),
            _ => unreachable!(),
        }
        work.settle();
        work.read(|view, _| {
            assert!(view.focus.owns(region), "{region:?}");
            assert_eq!(view.terminal_focused(), terminal);
        });
        work.keys("cmd-n");
        work.read(|view, _| {
            assert!(view.tree_edit.is_some(), "New File from {region:?}");
            assert!(view.owned_popup().is_none());
        });
        work.keys("escape");
    }

    work.update(|view, window, cx| view.focus_editor(window, cx));
    work.settle();
    work.keys("cmd-n");
    assert!(work.bounds("generate-popup").is_some());
    work.read(|view, _| assert!(view.tree_edit.is_none()));
}
