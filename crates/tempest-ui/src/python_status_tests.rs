use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

use gpui::{TestAppContext, prelude::*};
use tempest_python::{detect::Source, store};

use crate::{
    foundation::Foundation,
    python_test_support::{python_environment, write_python_tool},
    refactor_test_support::Workbench,
    state::{lsp::tests::process_group_alive, menu::Row, tooltip::Rect, trust::FolderTrust},
};

fn environment(root: &Path, name: &str) -> PathBuf {
    let directory = root.join(name);
    let bin = directory.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(directory.join("pyvenv.cfg"), "version = 3.12\n").unwrap();
    write_python_tool(&bin, "python", b"#!/bin/sh\nexit 0\n")
}

fn configure(work: &mut Workbench, directory: &Path, path: &Path, trusted: bool) {
    work.visual.executor().allow_parking();
    let root = work.read(|view, _| view.project_root.clone().unwrap());
    let mut trust = FolderTrust::load(root, directory.into());
    if trusted {
        trust = trust.persist().0;
    } else {
        trust.dont_trust();
    }
    work.update(|view, _, cx| {
        view.config_directory = Some(directory.into());
        view.lsp_environment.path = path.into();
        view.settings.project_errors = false;
        view.settings.eslint_enabled = false;
        view.folder_trust = Some(trust);
        view.sync_python_interpreters(false, cx);
    });
}

fn wait_for(work: &mut Workbench, source: Source) {
    work.until("interpreter discovery did not settle", |work| {
        work.read(|view, _| {
            view.python
                .model
                .entries
                .iter()
                .any(|entry| entry.source == source)
        })
    });
}

fn open_picker(work: &mut Workbench) {
    work.update(|view, _, cx| {
        view.toggle_python_interpreter_menu(
            Rect {
                x: 10.,
                y: 160.,
                width: 30.,
                height: 15.,
            },
            cx,
        );
        assert!(view.python_interpreter_menu_visible());
    });
}

fn rows(view: &Foundation) -> &[Row] {
    &view.menu.as_ref().unwrap().state.levels[0].rows
}

fn pick(work: &mut Workbench, row: &str) {
    work.update(|view, window, cx| {
        let index = rows(view)
            .iter()
            .position(|candidate| candidate.title().contains(row))
            .unwrap();
        let effect = view.menu.as_mut().unwrap().state.activate(0, index);
        view.menu_effect(effect, window, cx);
    });
}

#[gpui::test]
fn the_item_shows_the_version_and_environment_label(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    environment(root.path(), ".venv");
    let mut work = Workbench::new(root.path(), cx);
    configure(&mut work, support.path(), support.path(), true);
    wait_for(&mut work, Source::DotVenv);
    assert_eq!(
        work.read(|view, _| view.python_status_label()).as_deref(),
        Some("Python 3.12 (.venv)")
    );
    assert!(work.bounds("python-interpreter-status").is_some());
}

#[gpui::test]
fn a_project_with_only_system_python_shows_no_item_until_a_py_file_is_active(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    write_python_tool(support.path(), "python3", b"#!/bin/sh\nexit 0\n");
    let mut work = Workbench::new(root.path(), cx);
    configure(&mut work, support.path(), support.path(), false);
    work.until("the test PATH interpreter was not detected", |work| {
        work.read(|view, _| {
            view.python.model.entries.iter().any(|entry| {
                entry.source == Source::System
                    && entry
                        .path
                        .as_ref()
                        .is_some_and(|path| path.starts_with(support.path()))
            })
        })
    });
    assert!(work.read(|view, _| view.python_status_label()).is_none());
    assert!(work.bounds("python-interpreter-status").is_none());
    let file = work.write("example.py", "answer = 42\n");
    work.open(&file);
    assert_eq!(
        work.read(|view, _| view.python_status_label()).as_deref(),
        Some("Python (System) · needs trust")
    );
}

#[gpui::test]
fn the_item_is_hidden_without_a_python_file_or_environment(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    configure(&mut work, support.path(), support.path(), false);
    let file = work.write("README.md", "# Empty\n");
    work.open(&file);
    assert!(work.read(|view, _| view.python_status_label()).is_none());
}

#[gpui::test]
fn the_menu_lists_every_entry_with_relative_paths(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    for name in [".venv", "venv", ".conda"] {
        environment(root.path(), name);
    }
    let poetry_env = environment(root.path(), ".poetry");
    fs::write(root.path().join("poetry.lock"), "").unwrap();
    write_python_tool(
        support.path(),
        "poetry",
        format!(
            "#!/bin/sh\nprintf '%s\\n' '{}'\n",
            poetry_env.parent().unwrap().parent().unwrap().display()
        )
        .as_bytes(),
    );
    write_python_tool(support.path(), "python3", b"#!/bin/sh\nexit 0\n");
    let mut work = Workbench::new(root.path(), cx);
    configure(&mut work, support.path(), support.path(), true);
    work.update(|view, _, cx| {
        view.settings.python_conda_environment_path = ".conda".into();
        view.sync_python_interpreters(false, cx);
    });
    wait_for(&mut work, Source::Conda);
    open_picker(&mut work);
    work.read(|view, _| {
        let rows = rows(view);
        let choices: Vec<_> = rows.iter().filter(|row| row.choice.is_some()).collect();
        assert_eq!(choices.len(), 6);
        assert_eq!(choices[5].title(), "Restart Python Language Servers");
        assert!(!choices[5].enabled);
        for (row, path) in rows.iter().zip([
            ".venv/bin/python",
            "venv/bin/python",
            ".poetry/bin/python",
            ".conda/bin/python",
            "python3",
        ]) {
            assert!(row.title().ends_with(path), "{}", row.title());
            if path != "python3" {
                assert!(row.title().ends_with(&format!(" · {path}")));
            }
        }
        assert!(rows[0].checked);
        assert!(rows.iter().skip(1).all(|row| !row.checked));
    });
}

#[gpui::test]
fn picking_an_entry_persists_it_per_project(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    environment(root.path(), ".venv");
    let selected = environment(root.path(), "venv");
    let mut work = Workbench::new(root.path(), cx);
    configure(&mut work, support.path(), support.path(), true);
    wait_for(&mut work, Source::Venv);
    open_picker(&mut work);
    pick(&mut work, "(venv)");
    assert_eq!(
        store::load(support.path(), root.path()).unwrap(),
        Some(selected.clone())
    );
    assert!(store::load(support.path(), other.path()).unwrap().is_none());
    assert_eq!(
        work.read(|view, _| view.python.model.selected.clone()),
        Some(selected)
    );
}

#[gpui::test]
fn the_choice_survives_a_project_reopen(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    environment(root.path(), ".venv");
    let selected = environment(root.path(), "venv");
    let mut work = Workbench::new(root.path(), cx);
    configure(&mut work, support.path(), support.path(), true);
    wait_for(&mut work, Source::Venv);
    open_picker(&mut work);
    pick(&mut work, "(venv)");
    let mut reopened = Workbench::new(root.path(), cx);
    configure(&mut reopened, support.path(), support.path(), true);
    reopened.until("the persisted interpreter was not restored", |work| {
        work.read(|view, _| {
            view.python
                .model
                .current()
                .is_some_and(|entry| entry.source == Source::Venv)
        })
    });
    assert_eq!(
        reopened
            .read(|view, _| view.python_status_label())
            .as_deref(),
        Some("Python 3.12 (venv)")
    );
    assert!(
        store::load(support.path(), root.path())
            .unwrap()
            .unwrap()
            .ends_with(selected.strip_prefix(root.path()).unwrap())
    );
}

#[gpui::test]
fn a_missing_persisted_interpreter_falls_back_to_detection(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    environment(root.path(), ".venv");
    store::save(
        support.path(),
        root.path(),
        &root.path().join("gone/bin/python"),
    )
    .unwrap();
    let mut work = Workbench::new(root.path(), cx);
    configure(&mut work, support.path(), support.path(), true);
    wait_for(&mut work, Source::DotVenv);
    assert_eq!(
        work.read(|view, _| view.python.model.current().unwrap().source),
        Source::DotVenv
    );
}

#[gpui::test]
fn the_uv_row_copies_uv_sync(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    fs::write(root.path().join("uv.lock"), "").unwrap();
    let mut work = Workbench::new(root.path(), cx);
    configure(&mut work, support.path(), support.path(), true);
    wait_for(&mut work, Source::Uv);
    open_picker(&mut work);
    work.read(|view, _| {
        assert!(
            rows(view)
                .iter()
                .any(|row| row.title() == "uv environment not created" && !row.enabled)
        )
    });
    pick(&mut work, "Copy");
    assert_eq!(
        work.read(|_, app| app.read_from_clipboard().unwrap().text())
            .as_deref(),
        Some("uv sync")
    );
}

fn poetry(root: &Path, bin: &Path, commands: &str) {
    fs::write(root.join("poetry.lock"), "").unwrap();
    write_python_tool(bin, "poetry", format!("#!/bin/sh\n{commands}\n").as_bytes());
}

#[gpui::test]
fn the_poetry_probe_is_skipped_under_power_save_and_rerun_after(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    environment(root.path(), ".poetry");
    poetry(
        root.path(),
        support.path(),
        "echo ran > probe; echo \"$PWD/.poetry\"",
    );
    let file = root.path().join("probe");
    let mut work = Workbench::new(root.path(), cx);
    work.update(|view, _, cx| view.set_power_save(true, cx));
    configure(&mut work, support.path(), support.path(), true);
    open_picker(&mut work);
    work.settle();
    assert!(!file.exists());
    work.update(|view, _, cx| view.set_power_save(false, cx));
    wait_for(&mut work, Source::Poetry);
    assert!(file.is_file());
}

#[gpui::test]
fn an_untrusted_folder_lists_but_does_not_probe(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    environment(root.path(), ".venv");
    poetry(root.path(), support.path(), "echo ran > probe");
    let mut work = Workbench::new(root.path(), cx);
    configure(&mut work, support.path(), support.path(), false);
    wait_for(&mut work, Source::Poetry);
    open_picker(&mut work);
    work.read(|view, _| {
        assert!(
            rows(view)
                .iter()
                .any(|row| row.title().ends_with("needs trust") && !row.enabled)
        );
        assert!(view.python_status_label().unwrap().ends_with("needs trust"));
    });
    assert!(!root.path().join("probe").exists());
}

#[gpui::test]
fn a_dangling_venv_interpreter_is_listed_as_broken(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    let bin = python_environment(root.path());
    fs::remove_file(bin.join("python")).unwrap();
    symlink(bin.join("gone"), bin.join("python")).unwrap();
    let mut work = Workbench::new(root.path(), cx);
    configure(&mut work, support.path(), support.path(), true);
    wait_for(&mut work, Source::DotVenv);
    open_picker(&mut work);
    work.read(|view, _| {
        assert!(
            rows(view)
                .iter()
                .any(|row| row.title().contains(".venv/bin/python · broken") && !row.enabled)
        );
        assert!(
            rows(view)
                .iter()
                .any(|row| row.title() == "python3 -m venv --clear .venv")
        );
    });
}

#[gpui::test]
fn opening_the_menu_commits_a_composition(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let file = work.write("one.py", "");
    let id = work.open(&file);
    work.mark("tiếng");
    open_picker(&mut work);
    assert_eq!(work.text(id), "tiếng");
    work.keys("escape");
    assert_eq!(work.text(id), "tiếng");
}

#[gpui::test]
fn relative_paths_under_a_symlinked_root(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    let path = environment(root.path(), ".venv");
    let alias = support.path().join("linked");
    symlink(root.path(), &alias).unwrap();
    store::save(support.path(), &alias, &path.canonicalize().unwrap()).unwrap();
    let mut work = Workbench::new(&alias, cx);
    configure(&mut work, support.path(), support.path(), true);
    wait_for(&mut work, Source::DotVenv);
    open_picker(&mut work);
    work.read(|view, _| {
        assert_eq!(
            rows(view)[0].title(),
            "Python 3.12 (.venv) · .venv/bin/python"
        )
    });
}

#[gpui::test]
fn project_switch_cancels_the_poetry_probe(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let next = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    poetry(
        root.path(),
        support.path(),
        "echo $$ > pid; exec /bin/sleep 30",
    );
    let mut work = Workbench::new(root.path(), cx);
    let next = next.path().canonicalize().unwrap();
    work.visual.update(|_, cx| {
        crate::project_switch::install(support.path().into(), root.path(), |_| {}, cx)
    });
    configure(&mut work, support.path(), support.path(), true);
    let mut pid = 0;
    work.until("Poetry did not start", |_| {
        if let Some(started) = fs::read_to_string(root.path().join("pid"))
            .ok()
            .and_then(|pid| pid.trim().parse().ok())
        {
            pid = started;
        }
        pid != 0 && process_group_alive(pid)
    });
    work.update(|view, window, cx| view.request_project_switch(next.clone(), window, cx));
    let handle = work.update(|_, window, _| window.window_handle());
    let mut app = cx.clone();
    work.until("project switch did not finish", |_| {
        app.update_window(handle, |_, window, cx| {
            window
                .root::<gpui_component::Root>()
                .flatten()
                .and_then(|root| root.read(cx).view().clone().downcast::<Foundation>().ok())
                .is_some_and(|view| view.read(cx).project_root.as_ref() == Some(&next))
        })
        .unwrap()
    });
    assert!(!process_group_alive(pid));
}
