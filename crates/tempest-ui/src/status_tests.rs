use crate::input::tests::setup;
use gpui::TestAppContext;

#[gpui::test]
fn caret_position_widget_appears_at_the_right_of_the_statusbar(cx: &mut TestAppContext) {
    let (_temp, _owner, mut v) = setup(cx, "á😀e\u{301}\t\nx".as_bytes());
    let position = v
        .debug_bounds("caret-position")
        .expect("visible line:col widget");
    let bar = v.debug_bounds("statusbar").unwrap();
    assert!(position.right() <= bar.right());
    assert!(position.left() > bar.center().x);
    assert!((f32::from(position.center().y - bar.center().y)).abs() <= 0.5);
}

#[gpui::test]
fn caret_position_follows_navigation_tab_switches_and_composition_preview(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let (temp, owner, mut v) = setup(cx, "á😀\nline".as_bytes());
    let text =
        |v: &gpui::VisualTestContext| owner.read_with(v, |view, _| view.caret_position().unwrap());
    assert_eq!(text(&v), "1:1");
    let width = v.debug_bounds("caret-position").unwrap().size.width;
    v.simulate_keystrokes("cmd-right");
    v.run_until_parked();
    assert_eq!(text(&v), "1:3");
    assert_eq!(
        v.debug_bounds("caret-position").unwrap().size.width,
        width,
        "tabular digits keep equal-width columns"
    );
    v.simulate_keystrokes("cmd-down");
    assert_eq!(text(&v), "2:5");
    v.simulate_keystrokes("cmd-shift-up");
    assert_eq!(text(&v), "1:1", "display the head of a reversed selection");
    owner.update_in(&mut v, |view, window, cx| {
        view.replace_and_mark_text_in_range(None, "ế", Some(1..1), window, cx)
    });
    v.run_until_parked();
    assert_eq!(text(&v), "1:2");
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .to_string(),
            "á😀\nline"
        )
    });
    let path = temp.path().join("b.ts");
    std::fs::write(&path, "b").unwrap();
    owner.update(&mut v, |view, cx| view.open_document(path, cx));
    v.run_until_parked();
    assert_eq!(text(&v), "1:1");
    owner.update_in(&mut v, |view, window, cx| {
        view.switch_document(1, window, cx)
    });
    v.run_until_parked();
    assert_eq!(text(&v), "1:2");
}

#[gpui::test]
fn caret_position_is_absent_when_no_document_is_open(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"clean");
    owner.update(&mut v, |view, cx| view.close_document(1, cx));
    v.run_until_parked();
    assert!(v.debug_bounds("caret-position").is_none());
    owner.read_with(&v, |view, _| assert_eq!(view.caret_position(), None));
}

#[gpui::test]
fn ready_status_dot_matches_mock_inset(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = setup(cx, b"x");
    owner.update(&mut v, |view, cx| {
        let mut trust =
            crate::state::trust::FolderTrust::load(temp.path().into(), temp.path().join("trust"));
        trust.dont_trust();
        view.folder_trust = Some(trust);
        view.lsp_status.state = Some(tempest_lsp::lifecycle::State::Ready {
            encoding: tempest_lsp::lifecycle::Encoding::Utf16,
            generation: 1,
        });
        cx.notify();
    });
    v.run_until_parked();
    let dot = v.debug_bounds("status-ready-dot").unwrap();
    assert_eq!(f32::from(dot.origin.x), 18.);
    assert_eq!(f32::from(dot.size.width), 7.);
}

fn settings_window(
    cx: &mut TestAppContext,
    source: Option<&str>,
) -> (
    tempfile::TempDir,
    gpui::Entity<crate::foundation::Foundation>,
    gpui::VisualTestContext,
) {
    cx.executor().allow_parking(); // The config watcher runs on real native threads.
    use crate::{
        foundation::{Foundation, read_settings},
        state::theme::Appearance,
        theme_adapter::ThemeAdapter,
    };
    let directory = tempfile::Builder::new()
        .tempdir_in(std::env::temp_dir().canonicalize().unwrap())
        .unwrap();
    if let Some(source) = source {
        std::fs::write(directory.path().join("settings.json"), source).unwrap();
    }
    let settings = read_settings(directory.path());
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_global(ThemeAdapter::new(Appearance::Dark));
        crate::theme_adapter::register_fonts(cx);
        cx.bind_keys(crate::actions::key_bindings(cx));
    });
    let window = cx.add_window(|window, cx| {
        Foundation::with_settings(window, cx, directory.path().into(), settings)
    });
    let owner = window.root(cx).unwrap();
    cx.run_until_parked();
    (
        directory,
        owner,
        gpui::VisualTestContext::from_window(window.into(), cx),
    )
}

#[gpui::test]
fn invalid_settings_file_shows_file_and_line_in_the_status_bar(cx: &mut TestAppContext) {
    let (_directory, owner, mut v) =
        settings_window(cx, Some("{\n // config\n \"unknown\": true\n}"));
    let error = owner.read_with(&v, |view, _| view.settings_error.clone().unwrap());
    assert_eq!(
        (error.file.as_str(), error.line, error.column),
        ("settings.json", 3, 2)
    );
    let item = v
        .debug_bounds("config-error")
        .expect("visible configuration error");
    let bar = v.debug_bounds("statusbar").unwrap();
    assert!(item.left() >= bar.left() && item.right() <= bar.right());
    assert!(
        v.debug_bounds("config-error-location:settings.json:3:2")
            .is_some()
    );
    assert!(v.debug_bounds("config-error-message").is_some());
}

#[gpui::test]
fn invalid_settings_file_leaves_defaults_in_force(cx: &mut TestAppContext) {
    let (_directory, owner, v) =
        settings_window(cx, Some(r#"{"editor.fontSize":18,"theme":"unknown"}"#));
    owner.read_with(&v, |view, _| {
        assert_eq!(view.settings, crate::state::settings::Settings::default())
    });
}

#[gpui::test]
fn valid_settings_file_shows_no_error_item(cx: &mut TestAppContext) {
    let (_directory, owner, mut v) = settings_window(cx, Some(r#"{"editor.fontSize":18}"#));
    assert!(v.debug_bounds("config-error").is_none());
    owner.read_with(&v, |view, _| {
        assert!(view.settings_error.is_none());
        assert_eq!(view.settings.font_size, 18);
    });
}

#[gpui::test]
fn settings_are_in_force_on_the_first_render(cx: &mut TestAppContext) {
    cx.executor().allow_parking(); // The config watcher runs on real native threads.
    use crate::{
        foundation::{Foundation, read_settings},
        state::{settings::Settings, theme::Appearance},
        theme_adapter::ThemeAdapter,
    };
    use gpui::{AppContext, IntoElement, ParentElement, Render, Styled};
    struct Probe {
        view: gpui::Entity<Foundation>,
        first: std::rc::Rc<std::cell::RefCell<Option<Settings>>>,
    }
    impl Render for Probe {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            if self.first.borrow().is_none() {
                *self.first.borrow_mut() = Some(self.view.read(cx).settings.clone());
            }
            gpui::div().size_full().child(self.view.clone())
        }
    }
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join("settings.json"),
        r#"{"editor.fontSize":23,"theme":"light"}"#,
    )
    .unwrap();
    let settings = read_settings(directory.path());
    let first = std::rc::Rc::new(std::cell::RefCell::new(None));
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_global(ThemeAdapter::new(Appearance::Dark));
        crate::theme_adapter::register_fonts(cx);
    });
    cx.add_window(|window, cx| {
        let view =
            cx.new(|cx| Foundation::with_settings(window, cx, directory.path().into(), settings));
        Probe {
            view,
            first: first.clone(),
        }
    });
    cx.run_until_parked();
    let first = first.borrow();
    let first = first.as_ref().expect("first render recorded");
    assert_eq!(first.font_size, 23);
    assert_eq!(first.theme, crate::state::settings::Theme::Light);
}

#[gpui::test]
fn configuration_error_preserves_location_and_caret_when_message_is_truncated(
    cx: &mut TestAppContext,
) {
    let (directory, owner, mut v) = settings_window(cx, Some("{}"));
    let path = directory.path().join("a.ts");
    std::fs::write(&path, "x").unwrap();
    owner.update(&mut v, |view, cx| view.open_document(path, cx));
    v.run_until_parked();
    let caret = v.debug_bounds("caret-position").unwrap();
    owner.update(&mut v, |view, cx| {
        view.settings_error = Some(tempest_project::jsonc::ConfigError::at(
            "settings.json",
            "",
            0,
            "Long error message ".repeat(100),
        ));
        view.keymap_error = Some(tempest_project::jsonc::ConfigError::at(
            "keymap.json",
            "",
            0,
            "Other error",
        ));
        cx.notify();
    });
    v.run_until_parked();
    let item = v.debug_bounds("config-error").unwrap();
    let location = v
        .debug_bounds("config-error-location:settings.json:1:1")
        .unwrap();
    let server = v.debug_bounds("language-server-status").unwrap();
    assert!(f32::from(item.size.width) <= 480.);
    assert!(location.left() >= item.left() && location.right() <= item.right());
    assert!(f32::from(item.left() - server.right()) >= 16.);
    assert!(item.right() < caret.left());
    assert_eq!(v.debug_bounds("caret-position").unwrap(), caret);
    assert!(
        v.debug_bounds("config-error-location:keymap.json:1:1")
            .is_none()
    );
    owner.update(&mut v, |view, cx| {
        view.settings_error = None;
        cx.notify();
    });
    v.run_until_parked();
    assert!(
        v.debug_bounds("config-error-location:keymap.json:1:1")
            .is_some()
    );
}

#[gpui::test]
fn fixing_settings_syntax_removes_the_status_item(cx: &mut TestAppContext) {
    let (directory, owner, mut v) = settings_window(cx, Some("{\n\"editor.fontSize\": }"));
    assert!(v.debug_bounds("config-error").is_some());
    std::fs::write(
        directory.path().join("settings.json"),
        "{\n\"editor.fontSize\": 18}",
    )
    .unwrap();
    // Stay on the live reload stream: a direct apply can race its queued
    // startup snapshot and restore the old error before the next reload.
    wait_for_settings(&owner, &mut v, |view| {
        view.settings.font_size == 18 && view.settings_error.is_none()
    });
    assert!(v.debug_bounds("config-error").is_none());
    owner.read_with(&v, |view, _| assert_eq!(view.settings.font_size, 18));
}

#[gpui::test]
fn settings_action_creates_a_commented_default_file_and_opens_it(cx: &mut TestAppContext) {
    let (directory, owner, mut v) = settings_window(cx, None);
    assert!(!directory.path().join("settings.json").exists());
    v.update(|window, cx| assert!(window.is_action_available(&crate::actions::Settings, cx)));
    v.simulate_keystrokes("cmd-,");
    v.run_until_parked();
    let source = std::fs::read_to_string(directory.path().join("settings.json")).unwrap();
    assert_eq!(source, crate::state::settings::default_file());
    for spec in crate::state::settings::SETTINGS {
        assert!(source.contains(spec.description));
        assert!(source.contains(&format!("// \"{}\": {},", spec.key, (spec.default)())));
    }
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().expect("settings tab open");
        assert_eq!(doc.path, directory.path().join("settings.json"));
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), source);
        assert!(!doc.dirty);
    });
}

#[gpui::test]
fn existing_settings_file_is_opened_unchanged(cx: &mut TestAppContext) {
    let source = "{\n // keep my comment and invalid value\n \"editor.fontSize\": false\n}";
    let (directory, owner, mut v) = settings_window(cx, Some(source));
    let path = directory.path().join("settings.json");
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    v.simulate_keystrokes("cmd-,");
    v.run_until_parked();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), source);
    assert_eq!(
        std::fs::metadata(&path).unwrap().modified().unwrap(),
        modified
    );
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.path, path);
        assert_eq!(doc.buffer.as_ref().unwrap().to_string(), source);
    });
    v.simulate_keystrokes("cmd-,");
    v.run_until_parked();
    owner.read_with(&v, |view, _| assert_eq!(view.documents.tabs.len(), 1));
}

#[test]
fn generated_default_file_loads_without_error() {
    let source = crate::state::settings::default_file();
    let defaults = crate::state::settings::Settings::default();
    assert_eq!(
        crate::state::settings::load(&defaults, Some(&source)).unwrap(),
        defaults
    );
}

#[gpui::test]
fn settings_toolbar_button_opens_the_settings_file(cx: &mut TestAppContext) {
    let (directory, owner, mut v) = settings_window(cx, None);
    let bounds = v.debug_bounds("toolbar-settings").unwrap();
    v.simulate_click(bounds.center(), gpui::Modifiers::default());
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.documents.active().unwrap().path,
            directory.path().join("settings.json")
        )
    });
    let lines = owner.read_with(&v, |view, _| {
        view.tooltips
            .content_for("toolbar-settings")
            .unwrap()
            .lines()
    });
    assert_eq!(lines, ["Settings (⌘,)"]);
    assert!(crate::state::actions::ActionId::Settings.spec().is_built());
}

fn wait_for_settings(
    owner: &gpui::Entity<crate::foundation::Foundation>,
    v: &mut gpui::VisualTestContext,
    ready: impl Fn(&crate::foundation::Foundation) -> bool,
) {
    use std::{
        sync::mpsc,
        time::{Duration, Instant},
    };
    let (sender, receiver) = mpsc::channel();
    let observed = owner.clone();
    let _subscription = owner.update(v, |_, cx| {
        cx.observe(&observed, move |_, _, _| {
            let _ = sender.send(());
        })
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        v.run_until_parked();
        if owner.read_with(v, |view, _| ready(view)) {
            return;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "settings reload did not reach the expected state"
        );
        // Bound notification waits while pumping GPUI work woken by the native watcher.
        let _ = receiver.recv_timeout(remaining.min(Duration::from_millis(10)));
    }
}

#[gpui::test]
fn saving_valid_settings_applies_without_restart(cx: &mut TestAppContext) {
    let (directory, owner, mut v) = settings_window(cx, Some(r#"{"editor.fontSize":18}"#));
    let mut opened = tempest_project::open_file(directory.path().join("settings.json")).unwrap();
    opened
        .disk
        .save(
            &tempest_text::Buffer::new(r#"{"editor.fontSize":22,"editor.tabSize":2}"#),
            false,
        )
        .unwrap();
    wait_for_settings(&owner, &mut v, |view| view.settings.font_size == 22);
    owner.read_with(&v, |view, _| {
        assert_eq!(view.settings.tab_size, 2);
        assert!(view.settings_error.is_none());
    });
    assert!(v.debug_bounds("config-error").is_none());
}

#[gpui::test]
fn saving_invalid_settings_keeps_the_running_values_and_shows_the_error(cx: &mut TestAppContext) {
    let source = r#"{"editor.fontSize":18,"editor.tabSize":2}"#;
    let (directory, owner, mut v) = settings_window(cx, Some(source));
    let before = owner.read_with(&v, |view, _| view.settings.clone());
    for invalid in [
        "{",
        "",
        r#"{"editor.fontSize":22,"editor.tabSize":0}"#,
        r#"{"editor.fontSize":22,"unknown":true}"#,
    ] {
        std::fs::write(directory.path().join("settings.json"), invalid).unwrap();
        let expected = crate::state::settings::load(&before, Some(invalid)).unwrap_err();
        wait_for_settings(&owner, &mut v, |view| {
            view.settings_error.as_ref() == Some(&expected)
        });
        owner.read_with(&v, |view, _| assert_eq!(view.settings, before));
        assert!(v.debug_bounds("config-error").is_some());
    }
}

#[gpui::test]
fn fixing_the_file_clears_the_error(cx: &mut TestAppContext) {
    let (directory, owner, mut v) = settings_window(cx, Some("{"));
    assert!(v.debug_bounds("config-error").is_some());
    std::fs::write(
        directory.path().join("settings.json"),
        r#"{"editor.fontSize":20}"#,
    )
    .unwrap();
    wait_for_settings(&owner, &mut v, |view| {
        view.settings.font_size == 20 && view.settings_error.is_none()
    });
    assert!(v.debug_bounds("config-error").is_none());
}

#[gpui::test]
fn deleting_settings_json_restores_defaults_without_restart(cx: &mut TestAppContext) {
    let (directory, owner, mut v) =
        settings_window(cx, Some(r#"{"editor.fontSize":18,"theme":"dark"}"#));
    std::fs::write(directory.path().join("settings.json"), "{").unwrap();
    wait_for_settings(&owner, &mut v, |view| view.settings_error.is_some());
    std::fs::remove_file(directory.path().join("settings.json")).unwrap();
    wait_for_settings(&owner, &mut v, |view| {
        view.settings == crate::state::settings::Settings::default()
            && view.settings_error.is_none()
    });
    assert!(v.debug_bounds("config-error").is_none());
    // Recreating the file still works after deletion.
    std::fs::write(
        directory.path().join("settings.json"),
        r#"{"editor.fontSize":24}"#,
    )
    .unwrap();
    wait_for_settings(&owner, &mut v, |view| view.settings.font_size == 24);
}

#[gpui::test]
fn binary_settings_file_keeps_the_running_values_and_shows_an_error(cx: &mut TestAppContext) {
    let (directory, owner, mut v) = settings_window(cx, Some(r#"{"editor.fontSize":18}"#));
    std::fs::write(
        directory.path().join("settings.json"),
        b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\xff\xfe",
    )
    .unwrap();
    wait_for_settings(&owner, &mut v, |view| view.settings_error.is_some());
    owner.read_with(&v, |view, _| {
        assert_eq!(view.settings.font_size, 18);
        assert_eq!(view.settings_error.as_ref().unwrap().file, "settings.json");
    });
    assert!(v.debug_bounds("config-error").is_some());
}

#[gpui::test]
fn theme_switch_while_the_palette_is_open_keeps_it_open(cx: &mut TestAppContext) {
    use crate::{
        state::{settings::Theme, theme::Appearance},
        theme_adapter::ThemeAdapter,
    };
    let (directory, owner, mut v) = settings_window(cx, Some(r#"{"theme":"dark"}"#));
    v.simulate_keystrokes("cmd-shift-p");
    v.run_until_parked();
    owner.read_with(&v, |view, _| assert!(view.popup.is_some()));
    std::fs::write(
        directory.path().join("settings.json"),
        r#"{"theme":"light"}"#,
    )
    .unwrap();
    wait_for_settings(&owner, &mut v, |view| view.settings.theme == Theme::Light);
    owner.read_with(&v, |view, cx| {
        assert!(view.popup.is_some(), "a reload must not close the palette");
        assert_eq!(
            cx.global::<ThemeAdapter>().theme.appearance,
            Appearance::Light
        );
    });
    v.simulate_keystrokes("escape");
    owner.read_with(&v, |view, _| assert!(view.popup.is_none()));
}

fn missing_target_notes(files: &[&str]) -> Vec<tempest_project::watch::WatchError> {
    use std::{sync::mpsc, time::Duration};
    let directory = tempfile::tempdir().unwrap();
    for file in files {
        std::os::unix::fs::symlink(
            directory.path().join("absent").join(file),
            directory.path().join(file),
        )
        .unwrap();
    }
    let (sender, receiver) = mpsc::channel();
    let _watcher = tempest_project::watch::ConfigWatcher::new(directory.path(), move |result| {
        if let Err(note) = result {
            let _ = sender.send(note);
        }
    })
    .unwrap();
    files
        .iter()
        .map(|_| receiver.recv_timeout(Duration::from_secs(5)).unwrap())
        .collect()
}

#[gpui::test]
fn missing_keymap_note_does_not_hide_invalid_settings(cx: &mut TestAppContext) {
    let (_directory, owner, mut v) = setup(cx, b"x");
    let settings =
        crate::state::settings::load(&Default::default(), Some("{\n \"unknown\": true\n}"));
    owner.update(&mut v, |view, cx| view.apply_settings(settings, cx));
    let error = owner.read_with(&v, |view, _| view.settings_error.clone().unwrap());
    let note = missing_target_notes(&["keymap.json"]).pop().unwrap();
    owner.update(&mut v, |view, cx| {
        view.apply_configuration((None, None, Some(note)), cx)
    });
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(view.settings_error.as_ref(), Some(&error))
    });
    assert!(
        v.debug_bounds("config-error-location:settings.json:2:2")
            .is_some()
    );
    owner.update(&mut v, |view, cx| {
        view.apply_settings(Ok(Default::default()), cx)
    });
    v.run_until_parked();
    assert!(
        v.debug_bounds("config-error-location:keymap.json:1:1")
            .is_some()
    );
}

#[gpui::test]
fn per_file_missing_target_notes_do_not_hide_keymap_validation_errors(cx: &mut TestAppContext) {
    let (_directory, owner, mut v) = setup(cx, b"x");
    let keymap = crate::state::keymap::load(&Default::default(), Some("[\n {\"key\":false}\n]"));
    let error = keymap.clone().unwrap_err();
    owner.update(&mut v, |view, cx| {
        view.apply_configuration((None, Some(keymap), None), cx)
    });
    for note in missing_target_notes(&["settings.json", "keymap.json"]) {
        owner.update(&mut v, |view, cx| {
            view.apply_configuration((None, None, Some(note)), cx)
        });
    }
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(view.keymap_error.as_ref(), Some(&error));
        assert!(
            view.settings_error.is_none(),
            "availability notes are separate from validation errors"
        );
    });
    assert!(
        v.debug_bounds("config-error-location:keymap.json:2:2")
            .is_some()
    );
    owner.update(&mut v, |view, cx| {
        view.keymap_error = None;
        cx.notify();
    });
    v.run_until_parked();
    assert!(
        v.debug_bounds("config-error-location:settings.json:1:1")
            .is_some()
    );
    owner.update(&mut v, |view, cx| {
        view.apply_settings(Ok(Default::default()), cx)
    });
    v.run_until_parked();
    assert!(
        v.debug_bounds("config-error-location:keymap.json:1:1")
            .is_some()
    );
    owner.update(&mut v, |view, cx| {
        view.apply_configuration((None, Some(Ok(Default::default())), None), cx)
    });
    v.run_until_parked();
    assert!(v.debug_bounds("config-error").is_none());
}

#[gpui::test]
fn config_comment_identity_refreshes_when_the_settings_symlink_is_retargeted(
    cx: &mut TestAppContext,
) {
    let (directory, owner, mut v) = settings_window(cx, None);
    let old = directory.path().join("old.json");
    let new = directory.path().join("new.json");
    std::fs::write(&old, r#"{"editor.fontSize":18}"#).unwrap();
    std::fs::write(&new, r#"{"editor.fontSize":20}"#).unwrap();
    let link = directory.path().join("settings.json");
    std::os::unix::fs::symlink(&old, &link).unwrap();
    wait_for_settings(&owner, &mut v, |view| view.settings.font_size == 18);
    owner.update(&mut v, |view, cx| {
        view.open_document(old.clone(), cx);
        view.open_document(new.clone(), cx);
    });
    v.run_until_parked();
    let identities = |owner: &gpui::Entity<crate::foundation::Foundation>,
                      v: &mut gpui::VisualTestContext| {
        owner.update(v, |view, _| {
            let ids: Vec<_> = [old.as_path(), new.as_path()]
                .iter()
                .map(|path| {
                    view.documents
                        .tabs
                        .iter()
                        .find(|doc| doc.path == **path)
                        .unwrap()
                        .id
                })
                .collect();
            let before = tempest_syntax::config_identity_reads();
            let result: Vec<_> = ids
                .into_iter()
                .map(|id| {
                    view.documents.switch(id);
                    view.action_context().has_comment_token
                })
                .collect();
            assert_eq!(tempest_syntax::config_identity_reads() - before, 0);
            result
        })
    };
    assert_eq!(identities(&owner, &mut v), [true, false]);
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&new, &link).unwrap();
    wait_for_settings(&owner, &mut v, |view| view.settings.font_size == 20);
    assert_eq!(identities(&owner, &mut v), [false, true]);
}

#[gpui::test]
fn config_directory_alias_refreshes_comment_identity(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("first");
    let second = temp.path().join("second");
    for directory in [&first, &second] {
        std::fs::create_dir(directory).unwrap();
        std::fs::write(directory.join("settings.json"), r#"{"editor.fontSize":18}"#).unwrap();
    }
    let alias = temp.path().join("config");
    std::os::unix::fs::symlink(&first, &alias).unwrap();
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(crate::theme_adapter::ThemeAdapter::new(
            crate::state::theme::Appearance::Dark,
        ));
        crate::theme_adapter::register_fonts(app);
    });
    let window = cx.add_window(|window, cx| {
        crate::foundation::Foundation::with_settings(
            window,
            cx,
            alias.clone(),
            Ok(Default::default()),
        )
    });
    let owner = window.root(cx).unwrap();
    let mut v = gpui::VisualTestContext::from_window(window.into(), cx);
    let old = first.join("settings.json").canonicalize().unwrap();
    let new = second.join("settings.json").canonicalize().unwrap();
    let enabled = |view: &crate::foundation::Foundation, path: &std::path::Path| {
        tempest_syntax::comment_tokens_for_path(path, view.config_comment_paths.as_ref()).is_some()
    };
    // Startup receives defaults; only the watcher initial publish can apply
    // this value. Drain both startup tasks and that publish before retargeting.
    wait_for_settings(&owner, &mut v, |view| {
        view.settings.font_size == 18 && enabled(view, &old)
    });
    eprintln!("initial watcher publish applied before retargeting the alias");
    std::fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(&second, &alias).unwrap();
    wait_for_settings(&owner, &mut v, |view| enabled(view, &new));
    owner.read_with(&v, |view, _| assert!(!enabled(view, &old)));
}
