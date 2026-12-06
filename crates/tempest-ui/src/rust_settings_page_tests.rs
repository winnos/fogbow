use crate::{
    actions,
    foundation::read_settings,
    refactor_test_support::Workbench,
    state::{
        actions::ActionId,
        rust_scenes::RustScene,
        rust_settings::{CheckCommand, Field, analyzer},
        scenes::{Step, find},
        settings_dialog::Page,
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{EntityInputHandler, TestAppContext};
use std::{fs, path::Path};
use tempest_lsp::{lifecycle::State, web::ServerKind};

const ORIGINAL: &str = "{\r\n  // keep this\r\n  \"editor.tabSize\": 2,\r\n}\r\n";

fn workbench(root: &Path, config: &Path, cx: &mut TestAppContext) -> Workbench {
    fs::write(config.join("settings.json"), ORIGINAL).unwrap();
    let mut work = Workbench::new(root, cx);
    work.update(|view, _, cx| {
        view.prepare_rust_scene_driver("/usr/bin:/bin".into());
        view.config_directory = Some(config.to_owned());
        view.apply_settings(read_settings(config), cx);
    });
    work
}

fn open(work: &mut Workbench) {
    work.visual.dispatch_action(actions::RustSettings);
    work.settle();
    assert!(work.bounds("settings-rust-page").is_some());
}

fn focus(work: &Workbench) -> Option<Field> {
    work.read(|view, _| {
        view.settings_dialog
            .as_ref()
            .unwrap()
            .rust
            .as_ref()
            .unwrap()
            .focus
    })
}

fn enter_text(work: &mut Workbench, field: Field, value: &str) {
    work.click(field.key());
    work.keys("home shift-end");
    work.update(|view, window, cx| view.replace_text_in_range(None, value, window, cx));
    work.settle();
}

#[gpui::test]
fn rust_settings_is_last_under_languages_and_opens_from_the_palette(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = workbench(root.path(), config.path(), cx);
    work.visual
        .dispatch_action(actions::TypeScriptServerSettings);
    work.settle();
    let web = work.bounds("settings-web-languages").unwrap();
    let rust = work.bounds("settings-rust").unwrap();
    let next_group = work.bounds("settings-version-control").unwrap();
    assert_eq!(web.bottom(), rust.top());
    assert_eq!(rust.bottom(), next_group.top());
    work.click("settings-rust");
    assert!(work.bounds("settings-rust-page").is_some());
    work.keys("escape");
    work.keys("cmd-shift-p");
    work.visual.simulate_input("Rust Settings");
    work.read(|view, _| {
        let popup = view.popup.as_ref().unwrap();
        let selected = &popup.state.filtered[popup.state.selected.unwrap()];
        assert_eq!(popup.actions[selected.index], ActionId::RustSettings);
        assert!(popup.state.items[selected.index].enabled);
    });
    work.keys("enter");
    crate::web_completion_tests::frame(&mut work);
    assert!(work.bounds("settings-rust-page").is_some());
}

#[gpui::test]
fn rust_settings_applies_each_control_through_the_jsonc_writer_and_reloads(
    cx: &mut TestAppContext,
) {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("real project");
    let link = temp.path().join("linked project");
    fs::create_dir(&root).unwrap();
    symlink(&root, &link).unwrap();
    let program = root.join("fake analyzer");
    fs::write(&program, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let config = tempfile::tempdir().unwrap();
    let path = config.path().join("settings.json");
    let mut work = workbench(&link, config.path(), cx);
    open(&mut work);
    for (field, value) in [
        (Field::Path, "fake analyzer"),
        (Field::Arguments, "--log-file 'analyzer log'"),
        (Field::Features, "a, b"),
    ] {
        enter_text(&mut work, field, value);
    }
    work.click("settings-rust-clippy");
    assert_eq!(fs::read_to_string(&path).unwrap(), ORIGINAL);
    work.click("settings-rust-apply");
    let stored = fs::read_to_string(&path).unwrap();
    let mut other_content = stored.clone();
    for (field, value) in [
        (Field::Path, "fake analyzer"),
        (Field::Arguments, "--log-file 'analyzer log'"),
        (Field::Features, "a, b"),
        (Field::Command, "clippy"),
    ] {
        let row = format!("\r\n  \"{}\": \"{value}\",", field.key());
        assert!(stored.contains(&row), "{field:?}");
        other_content = other_content.replacen(&row, "", 1);
    }
    assert_eq!(other_content, ORIGINAL);
    work.read(|view, _| {
        assert_eq!(view.settings, read_settings(config.path()).unwrap());
        let effective = analyzer(&view.settings);
        assert_eq!(effective.path.as_deref(), Some(Path::new("fake analyzer")));
        assert_eq!(effective.args, ["--log-file", "analyzer log"]);
        assert_eq!(effective.check_command, "clippy");
        assert_eq!(effective.features, ["a", "b"]);
    });

    work.click("settings-rust-check");
    work.keys("enter");
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        stored.replace("\"clippy\"", "\"check\"")
    );
    assert_eq!(
        work.read(|view, _| view.settings.rust_check_command),
        CheckCommand::Check
    );
}

#[gpui::test]
fn rust_settings_reports_invalid_path_inline_without_writing(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = workbench(root.path(), config.path(), cx);
    open(&mut work);
    enter_text(&mut work, Field::Path, "missing/rust-analyzer");
    work.keys("enter");
    assert!(work.bounds("settings-rust-error").is_some());
    assert_eq!(
        fs::read_to_string(config.path().join("settings.json")).unwrap(),
        ORIGINAL
    );
    assert!(work.read(|view, _| view.settings.rust_analyzer_path.is_empty()));
    work.read(|view, _| {
        assert_eq!(
            view.settings_dialog
                .as_ref()
                .unwrap()
                .rust
                .as_ref()
                .unwrap()
                .error
                .as_deref(),
            Some("Server path must point to an executable file.")
        );
    });
}

#[gpui::test]
fn rust_settings_tabs_in_visual_order_and_shifts_back(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = workbench(root.path(), config.path(), cx);
    open(&mut work);
    assert_eq!(focus(&work), None);
    let order = [
        Field::Path,
        Field::Arguments,
        Field::Command,
        Field::Features,
    ];
    for field in order {
        work.keys("tab");
        assert_eq!(focus(&work), Some(field));
        if field == Field::Command {
            work.keys("right");
            work.read(|view, _| {
                assert!(view.text_target().is_none());
                assert_eq!(
                    view.settings_dialog
                        .as_ref()
                        .unwrap()
                        .rust
                        .as_ref()
                        .unwrap()
                        .command,
                    CheckCommand::Clippy
                );
            });
        }
    }
    work.keys("tab");
    assert_eq!(focus(&work), None);
    for field in order.into_iter().rev() {
        work.keys("shift-tab");
        assert_eq!(focus(&work), Some(field));
    }
    work.keys("shift-tab");
    assert_eq!(focus(&work), None);
}

#[gpui::test]
fn each_field_telex_enter_escape_tab_while_composing(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = workbench(root.path(), config.path(), cx);
    open(&mut work);
    for field in [Field::Path, Field::Arguments, Field::Features] {
        for key in ["escape", "enter", "tab"] {
            enter_text(&mut work, field, "previous");
            work.keys("home shift-end");
            work.mark("tie");
            work.mark("tiếng");
            work.update(|view, window, cx| {
                assert_eq!(view.marked_text_range(window, cx), Some(0..5));
                assert_eq!(view.text_target().unwrap().text(), "tiếng");
                assert_eq!(view.text_target().unwrap().buffer.serialize(), "previous");
            });
            work.keys(key);
            assert_eq!(focus(&work), Some(field));
            work.read(|view, _| {
                let input = view.text_target().unwrap();
                assert!(input.composition().is_none(), "{field:?} {key}");
                assert_eq!(
                    input.text(),
                    if key == "escape" {
                        "previous"
                    } else {
                        "tiếng"
                    }
                );
            });
            assert_eq!(
                fs::read_to_string(config.path().join("settings.json")).unwrap(),
                ORIGINAL
            );
        }
    }
    work.keys("escape");
    assert!(work.bounds("settings-rust-page").is_none());
}

#[gpui::test]
fn rust_settings_opens_from_the_status_menu_and_copies_its_install_command(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = workbench(root.path(), config.path(), cx);
    let rust = work.write("lib.rs", "pub struct Greeting;\n");
    work.open(&rust);
    let command = "rustup component add rust-analyzer --toolchain nightly";
    work.update(|view, _, cx| {
        view.web_lsp.scene_status = Some((
            ServerKind::Rust,
            State::NotFound(format!(
                "rust-analyzer is not installed for nightly. Run `{command}`"
            )),
        ));
        cx.notify();
    });
    work.settle();
    work.click("web-server-status");
    work.read(|view, _| {
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        let settings = rows.last().unwrap();
        assert!(settings.enabled);
        assert_eq!(settings.action, Some(ActionId::RustSettings));
    });
    work.click("menu-row-0-5");
    assert!(work.bounds("settings-rust-install-command").is_some());
    work.click("settings-rust-install-copy");
    work.visual.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some(command)
        );
    });
}

#[gpui::test]
fn rust_settings_scene_reaches_idle_in_both_squall_themes(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rust-sample");
    let registered = find("rust-settings").unwrap();
    let scene = RustScene::Settings;
    assert!(registered.tree_required);
    assert_eq!(
        registered.steps,
        &[Step::ShowShell, Step::MainTree, Step::Rust(scene)]
    );
    for appearance in [Appearance::Dark, Appearance::Light] {
        let mut work = Workbench::new(&fixture, cx);
        work.update(|view, window, cx| {
            window.activate_window();
            cx.set_global(ThemeAdapter::new(appearance));
            view.prepare_rust_scene_driver("/usr/bin:/bin".into());
        });
        crate::rust_scenes_tests::arrange_until_ready(&mut work, scene);
        assert!(work.bounds("settings-rust-page").is_some());
        assert!(work.bounds("settings-rust-install-copy").is_some());
        work.read(|view, cx| {
            assert_eq!(cx.global::<ThemeAdapter>().theme.appearance, appearance);
            assert!(view.scene_caret_held());
            assert!(view.text_target().is_none());
            let dialog = view.settings_dialog.as_ref().unwrap();
            assert_eq!(dialog.page, Page::Rust);
            let draft = dialog.rust.as_ref().unwrap();
            assert_eq!(draft.command, CheckCommand::Clippy);
            for field in [Field::Path, Field::Arguments, Field::Features] {
                assert!(!draft.input(field).unwrap().text().is_empty());
            }
        });
        work.update(|view, _, _| assert!(view.take_web_language_servers_for_shutdown().is_empty()));
    }
}

fn draft_text(work: &Workbench, field: Field) -> String {
    work.read(|view, _| {
        view.settings_dialog
            .as_ref()
            .unwrap()
            .rust
            .as_ref()
            .unwrap()
            .input(field)
            .unwrap()
            .text()
            .to_string()
    })
}

#[gpui::test]
fn rust_settings_clicking_apply_commits_a_telex_path_and_saves_it(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().unwrap();
    let program = root.path().join("phân tích");
    fs::write(&program, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = workbench(root.path(), config.path(), cx);
    open(&mut work);
    enter_text(&mut work, Field::Path, "phân ");
    work.mark("tich");
    work.mark("tích");
    work.update(|view, window, cx| {
        // "phân " is five UTF-16 units; the marked word follows it.
        assert_eq!(view.marked_text_range(window, cx), Some(5..9));
        assert_eq!(view.text_target().unwrap().text(), "phân tích");
    });
    work.click("settings-rust-apply");
    work.read(|view, _| {
        assert!(view.text_target().unwrap().composition().is_none());
        assert_eq!(view.settings.rust_analyzer_path, "phân tích");
        let draft = view
            .settings_dialog
            .as_ref()
            .unwrap()
            .rust
            .as_ref()
            .unwrap();
        assert_eq!(draft.error, None);
        assert_eq!(draft.focus, Some(Field::Path));
    });
    let stored = fs::read_to_string(config.path().join("settings.json")).unwrap();
    assert!(
        stored.contains("\"rust.analyzer.path\": \"phân tích\""),
        "{stored}"
    );
}

#[gpui::test]
fn rust_settings_clicking_another_field_commits_telex_into_the_first_only(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = workbench(root.path(), config.path(), cx);
    open(&mut work);
    enter_text(&mut work, Field::Features, "nhanh");
    enter_text(&mut work, Field::Arguments, "--log-file ");
    work.mark("nhat");
    work.mark("nhật");
    work.click(Field::Features.key());
    assert_eq!(focus(&work), Some(Field::Features));
    assert_eq!(draft_text(&work, Field::Arguments), "--log-file nhật");
    assert_eq!(draft_text(&work, Field::Features), "nhanh");
    work.update(|view, window, cx| {
        assert_eq!(view.marked_text_range(window, cx), None);
        assert!(view.text_target().unwrap().composition().is_none());
    });

    // A second composition belongs to the newly focused field; Escape drops it
    // without touching the committed Arguments text.
    work.keys("end");
    work.mark(" aw");
    work.mark(" ă");
    work.update(|view, window, cx| {
        assert_eq!(view.marked_text_range(window, cx), Some(5..7));
        assert_eq!(view.text_target().unwrap().text(), "nhanh ă");
    });
    work.keys("escape");
    assert_eq!(focus(&work), Some(Field::Features));
    assert_eq!(draft_text(&work, Field::Features), "nhanh");
    assert_eq!(draft_text(&work, Field::Arguments), "--log-file nhật");
    assert_eq!(
        fs::read_to_string(config.path().join("settings.json")).unwrap(),
        ORIGINAL
    );

    work.keys("enter");
    let stored = fs::read_to_string(config.path().join("settings.json")).unwrap();
    assert!(
        stored.contains("\"rust.analyzer.arguments\": \"--log-file nhật\""),
        "{stored}"
    );
    assert!(
        stored.contains("\"rust.cargo.features\": \"nhanh\""),
        "{stored}"
    );
    work.read(|view, _| {
        assert_eq!(view.settings.rust_analyzer_arguments, "--log-file nhật");
        assert_eq!(analyzer(&view.settings).args, ["--log-file", "nhật"]);
    });
}
