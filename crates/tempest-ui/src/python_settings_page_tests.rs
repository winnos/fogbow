use super::{BASEDPYRIGHT, REFORMAT, RUFF};
use gpui::{TestAppContext, size};
use std::{fs, os::unix::fs::symlink, path::Path};
use tempest_lsp::web::ServerKind;
use tempest_python::detect::{Source, project_relative};

use crate::{
    actions,
    python_test_support::{python_environment, write_python_tool},
    refactor_test_support::Workbench,
    state::{settings::Settings, theme::Appearance, trust::FolderTrust},
    theme_adapter::{ThemeAdapter, length},
};

const SOURCE: &str =
    "{\n  // Keep the memory limit.\n  \"typescript.tsserver.maxMemory\": 4096\n}\n";

fn fixture(root: &Path, support: &Path, trusted: bool, cx: &mut TestAppContext) -> Workbench {
    cx.executor().allow_parking();
    fs::write(support.join("settings.json"), SOURCE).unwrap();
    let mut work = Workbench::new(root, cx);
    work.visual
        .simulate_resize(size(length(1440.), length(900.)));
    let mut trust = FolderTrust::load(root.to_owned(), support.into());
    if trusted {
        trust = trust.persist().0;
    } else {
        trust.dont_trust();
    }
    work.update(|view, _, cx| {
        view.config_directory = Some(support.into());
        view.lsp_environment.path = support.into();
        view.folder_trust = Some(trust);
        view.settings.typescript_max_memory = 4096;
        view.sync_python_interpreters(true, cx);
    });
    work
}

fn open(work: &mut Workbench) {
    work.visual.dispatch_action(actions::PythonSettings);
    work.settle();
    assert!(work.bounds("settings-python-page").is_some());
}

fn conda_path(work: &mut Workbench, path: &str) {
    work.click("settings-python-conda-path");
    work.keys("home shift-end");
    if path.is_empty() {
        work.keys("backspace");
    } else {
        work.visual.simulate_input(path);
        work.settle();
    }
}

#[gpui::test]
fn interpreter_rows_match_the_picker_and_select_the_same_store(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    let first = python_environment(root.path()).join("python");
    let bin = root.path().join("venv/bin");
    fs::create_dir_all(&bin).unwrap();
    let second = write_python_tool(&bin, "python", b"#!/bin/sh\nexit 0\n");
    let mut work = fixture(root.path(), support.path(), true, cx);
    open(&mut work);
    work.until("interpreter rows did not load", |work| {
        work.read(|view, _| view.python.model.entries.len() == 2)
    });
    work.read(|view, _| {
        let paths: Vec<_> = view
            .python
            .model
            .entries
            .iter()
            .map(|entry| project_relative(root.path(), entry.selectable().unwrap()))
            .collect();
        assert_eq!(
            paths,
            [Path::new(".venv/bin/python"), Path::new("venv/bin/python")]
        );
        assert_eq!(
            project_relative(root.path(), view.python.model.selected.as_deref().unwrap()),
            project_relative(root.path(), &first),
        );
    });
    assert!(work.bounds("settings-python-interpreter-0").is_some());
    work.click("settings-python-interpreter-1");
    let stored = tempest_python::store::load(support.path(), root.path())
        .unwrap()
        .unwrap();
    assert_eq!(
        project_relative(root.path(), &stored),
        project_relative(root.path(), &second)
    );
}

#[gpui::test]
fn applying_and_clearing_the_conda_path_updates_interpreters(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    let bin = root.path().join("thư mục/bin");
    fs::create_dir_all(&bin).unwrap();
    write_python_tool(&bin, "python", b"#!/bin/sh\nexit 0\n");
    let mut work = fixture(root.path(), support.path(), true, cx);
    open(&mut work);
    let has_conda = |work: &Workbench| {
        work.read(|view, _| {
            view.python
                .model
                .entries
                .iter()
                .any(|entry| entry.source == Source::Conda)
        })
    };
    conda_path(&mut work, "thư mục");
    work.keys("enter");
    work.until("the conda entry did not appear", has_conda);
    work.read(|view, _| {
        assert_eq!(view.settings.python_conda_environment_path, "thư mục");
        assert_eq!(view.settings.typescript_max_memory, 4096);
        assert_eq!(view.settings_dialog.as_ref().unwrap().memory.text(), "4096");
    });
    conda_path(&mut work, "");
    work.click("settings-python-conda-apply");
    work.until("the conda entry was not removed", |work| !has_conda(work));
    let source = fs::read_to_string(support.path().join("settings.json")).unwrap();
    assert!(source.contains("// Keep the memory limit."));
    assert!(source.contains(r#""python.condaEnvironmentPath": """#));
}

#[gpui::test]
fn enter_escape_and_tab_in_the_conda_field_act_only_on_marked_text(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let root = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    let mut work = fixture(root.path(), support.path(), true, cx);
    open(&mut work);
    for (key, mark, text) in [
        ("enter", "tiếng", "tiếng"),
        ("escape", "đường", "tiếng"),
        ("tab", "thư mục", "thư mục"),
    ] {
        work.keys("home shift-end");
        work.mark(mark);
        work.update(|view, window, cx| {
            assert_eq!(
                view.marked_text_range(window, cx),
                Some(0..mark.encode_utf16().count())
            );
        });
        work.keys(key);
        work.read(|view, _| {
            let dialog = view.settings_dialog.as_ref().unwrap();
            assert_eq!(dialog.conda_path.buffer.serialize(), text);
            assert!(dialog.conda_path.composition().is_none());
            assert_eq!(dialog.memory.buffer.serialize(), "4096");
        });
        assert_eq!(
            fs::read_to_string(support.path().join("settings.json")).unwrap(),
            SOURCE
        );
    }
}

#[gpui::test]
fn each_missing_tool_shows_its_command_and_copy_writes_it(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    python_environment(root.path());
    let mut work = fixture(root.path(), support.path(), true, cx);
    open(&mut work);
    work.until("tool discovery did not complete", |work| {
        work.read(|view, _| view.python.tools.is_some())
    });
    for (button, package) in [
        ("settings-python-copy-basedpyright", "basedpyright"),
        ("settings-python-copy-ruff", "ruff"),
        ("settings-python-copy-debugpy", "debugpy"),
        ("settings-python-copy-pytest", "pytest"),
    ] {
        work.click(button);
        assert_eq!(
            work.read(|_, cx| cx.read_from_clipboard().unwrap().text())
                .as_deref(),
            Some(format!(".venv/bin/python -m pip install {package}").as_str()),
        );
    }
}

#[gpui::test]
fn the_python_checkboxes_write_the_existing_settings(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    let mut work = fixture(root.path(), support.path(), true, cx);
    open(&mut work);
    for key in [BASEDPYRIGHT.key, RUFF.key, REFORMAT.key] {
        work.click(key);
    }
    let source = fs::read_to_string(support.path().join("settings.json")).unwrap();
    let persisted = crate::state::settings::load(&Settings::default(), Some(&source)).unwrap();
    assert!(!persisted.python_language_server_enabled);
    assert!(!persisted.ruff_enabled);
    assert!(persisted.actions_on_save_reformat_python);
    work.read(|view, _| assert_eq!(view.settings, persisted));
}

#[gpui::test]
fn project_interpreter_settings_are_read_only_before_trust(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    python_environment(root.path());
    let mut work = fixture(root.path(), support.path(), false, cx);
    open(&mut work);
    work.click("settings-python-conda-path");
    assert!(work.read(|view, _| view.text_target().is_none()));
    work.keys("enter");
    assert_eq!(
        fs::read_to_string(support.path().join("settings.json")).unwrap(),
        SOURCE
    );
}

#[gpui::test]
fn tool_paths_are_relative_under_a_symlinked_root(cx: &mut TestAppContext) {
    let stage = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    let real = stage.path().join("real");
    fs::create_dir(&real).unwrap();
    let alias = stage.path().join("linked");
    symlink(&real, &alias).unwrap();
    let bin = python_environment(&real);
    write_python_tool(&bin, "basedpyright-langserver", b"#!/bin/sh\nexit 0\n");
    let mut work = fixture(&alias, support.path(), true, cx);
    open(&mut work);
    work.until("tool discovery did not complete", |work| {
        work.read(|view, _| view.python.tools.is_some())
    });
    work.read(|view, _| {
        let state = view.python.tools.as_ref().unwrap();
        let detail = view.python_server_tool(
            ServerKind::Python,
            BASEDPYRIGHT,
            "basedpyright",
            Some(&state.basedpyright),
            &alias,
        );
        assert_eq!(
            detail.detail,
            ".venv/bin/basedpyright-langserver · Not started"
        );
    });
}

#[gpui::test]
fn the_python_settings_scene_reaches_idle_in_both_themes(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    fs::write(root.path().join("uv.lock"), "").unwrap();
    for appearance in [Appearance::Dark, Appearance::Light] {
        let mut work = fixture(root.path(), support.path(), true, cx);
        work.update(|view, window, cx| {
            cx.set_global(ThemeAdapter::new(appearance));
            view.prepare_python_scene_driver();
            view.arrange_python_settings_scene(window, cx);
        });
        let languages = work.bounds("settings-languages-group").unwrap();
        let web = work.bounds("settings-web-languages").unwrap();
        let python = work.bounds("settings-python").unwrap();
        let version_control = work.bounds("settings-version-control").unwrap();
        assert!(languages.bottom() <= web.top());
        assert!(web.bottom() <= python.top());
        assert!(python.bottom() <= version_control.top());
        assert!(work.bounds("settings-python-group").is_none());
        assert!(work.bounds("settings-python-page").is_some());
        assert!(work.bounds("settings-python-copy-debugpy").is_some());
        assert!(work.bounds("settings-python-copy-ruff").is_some());
        assert!(work.bounds("settings-python-copy-pytest").is_none());
        work.read(|view, _| {
            assert!(view.scene_caret_held());
            assert!(view.settings_sidebar_revealed());
            assert!(view.input.line_bounds.is_some());
            assert!(!view.settings.actions_on_save_reformat_python);
        });
    }
}

#[gpui::test]
fn missing_basedpyright_without_an_interpreter_has_a_settings_copy(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    let mut work = fixture(root.path(), support.path(), true, cx);
    open(&mut work);
    work.until("the Python tools did not settle", |work| {
        work.read(|view, _| view.python.tools.is_some())
    });
    work.read(|view, _| assert!(view.python.model.current().is_none()));
    work.click("settings-python-copy-basedpyright");
    cx.update(|app| {
        assert_eq!(
            app.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some("pipx install basedpyright")
        );
    });
}

#[gpui::test]
fn a_uv_project_without_an_interpreter_copies_the_uv_command_in_settings(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    fs::write(root.path().join("uv.lock"), "").unwrap();
    let mut work = fixture(root.path(), support.path(), true, cx);
    open(&mut work);
    work.until("the Python tools did not settle", |work| {
        work.read(|view, _| view.python.tools.is_some())
    });
    work.read(|view, _| assert!(view.python.model.current().is_none()));
    work.click("settings-python-copy-basedpyright");
    cx.update(|app| {
        assert_eq!(
            app.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some("uv add --dev basedpyright")
        );
    });
}
