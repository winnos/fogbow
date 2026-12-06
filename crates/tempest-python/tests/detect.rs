#![cfg(unix)]

use std::{
    ffi::OsStr,
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::{Duration, UNIX_EPOCH},
};
use tempest_python::{
    detect::{Interpreter, PoetryProbe, Source, interpreters, project_relative},
    store,
    tools::{self, Manager, has_module, install_command},
};

fn executable(path: &Path, source: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, source).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn python_at(environment: &Path) -> PathBuf {
    let path = environment.join("bin/python");
    executable(&path, "#!/bin/sh\nexit 77\n");
    path
}

// A temporary empty directory supplies PATH when System is not under test.
fn project_rows(root: &Path, selected: Option<&Path>) -> Vec<Interpreter> {
    let empty_path = tempfile::tempdir().unwrap();
    interpreters(root, selected, None, None, empty_path.path().as_os_str())
}

#[test]
fn the_persisted_choice_wins_while_it_exists() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let dot_venv = python_at(&root.join(".venv"));
    let chosen = python_at(&root.join("venv"));
    let rows = project_rows(root, Some(&chosen));
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].selectable(), Some(chosen.as_path()));
    assert_eq!(rows[0].source, Source::Venv);
    fs::remove_file(&chosen).unwrap();
    let rows = project_rows(root, Some(&chosen));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].selectable(), Some(dot_venv.as_path()));
}

#[test]
fn dot_venv_is_found_and_labelled_uv_or_poetry() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let python = python_at(&root.join(".venv"));
    let poetry = root.join("poetry.lock");
    let uv = root.join("uv.lock");
    for (marker, source, label) in [(&poetry, Source::Poetry, "poetry"), (&uv, Source::Uv, "uv")] {
        fs::write(marker, "").unwrap();
        let rows = project_rows(root, None);
        assert_eq!(rows[0].source, source);
        assert_eq!(rows[0].source.label(), label);
        assert_eq!(rows[0].selectable(), Some(python.as_path()));
    }
}

#[test]
fn venv_is_found_after_dot_venv() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    python_at(&root.join(".venv"));
    let venv = python_at(&root.join("venv"));
    let rows = project_rows(root, None);
    assert_eq!(rows[0].source, Source::DotVenv);
    assert_eq!(rows[1].source, Source::Venv);
    assert_eq!(rows[1].selectable(), Some(venv.as_path()));
}

#[test]
fn the_conda_path_is_listed_only_when_configured_and_present() {
    let project = tempfile::tempdir().unwrap();
    let env = tempfile::tempdir().unwrap();
    let empty_path = tempfile::tempdir().unwrap();
    let python = python_at(env.path());
    let rows = |conda| {
        interpreters(
            project.path(),
            None,
            None,
            conda,
            empty_path.path().as_os_str(),
        )
    };
    assert!(rows(None).is_empty());
    assert_eq!(rows(Some(env.path()))[0].source, Source::Conda);
    fs::remove_file(python).unwrap();
    assert!(rows(Some(env.path())).is_empty());
}

#[test]
fn system_python_is_last() {
    let project = tempfile::tempdir().unwrap();
    let environments = tempfile::tempdir().unwrap();
    let root = project.path();
    let poetry = environments.path().join("poetry");
    let conda = environments.path().join("conda");
    let system = environments.path().join("system");
    for env in [&root.join(".venv"), &root.join("venv"), &poetry, &conda] {
        python_at(env);
    }
    let system_python = system.join("python3");
    executable(&system_python, "#!/bin/sh\nexit 77\n");
    let rows = interpreters(root, None, Some(&poetry), Some(&conda), system.as_os_str());
    let sources: Vec<_> = rows.iter().map(|row| row.source).collect();
    assert_eq!(
        sources,
        [
            Source::DotVenv,
            Source::Venv,
            Source::Poetry,
            Source::Conda,
            Source::System
        ]
    );
    assert_eq!(
        rows.last().unwrap().selectable(),
        Some(system_python.as_path())
    );
}

#[test]
fn the_version_comes_from_pyvenv_cfg_then_the_file_name() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let environment = root.join(".venv");
    python_at(&environment);
    executable(&environment.join("bin/python3.11"), "#!/bin/sh\nexit 77\n");
    executable(&environment.join("bin/python3.9"), "#!/bin/sh\nexit 77\n");
    let config = environment.join("pyvenv.cfg");
    fs::write(&config, "version_info = 3.12.5.final.0\nversion = 3.12.5\n").unwrap();
    assert_eq!(
        project_rows(root, None)[0].version.as_deref(),
        Some("3.12.5")
    );
    fs::write(&config, "version_info = 3.12.5\n").unwrap();
    assert_eq!(
        project_rows(root, None)[0].version.as_deref(),
        Some("3.12.5")
    );
    fs::remove_file(config).unwrap();
    assert_eq!(project_rows(root, None)[0].version.as_deref(), Some("3.11"));
}

#[test]
fn the_interpreter_path_is_not_canonicalised() {
    let project = tempfile::tempdir().unwrap();
    let system = tempfile::tempdir().unwrap();
    let root = project.path();
    let python = root.join(".venv/bin/python");
    fs::create_dir_all(python.parent().unwrap()).unwrap();
    symlink(python_at(system.path()), &python).unwrap();
    let rows = project_rows(root, None);
    assert_eq!(rows[0].selectable(), Some(python.as_path()));
}

#[test]
fn uv_lock_without_an_environment_gives_the_sync_row() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    fs::write(root.join("uv.lock"), "").unwrap();
    let rows = project_rows(root, None);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].source, Source::Uv);
    assert_eq!(rows[0].selectable(), None);
    let hint = rows[0].unavailable.as_ref().unwrap();
    assert_eq!(hint.reason, "uv environment not created");
    assert_eq!(hint.repair, "uv sync");
}

#[test]
fn a_dangling_venv_interpreter_is_listed_as_broken() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let python = root.join(".venv/bin/python");
    fs::create_dir_all(python.parent().unwrap()).unwrap();
    symlink(root.join("removed-python"), &python).unwrap();
    let fallback = python_at(&root.join("venv"));
    let rows = project_rows(root, Some(&python));
    assert_eq!(rows[0].path.as_deref(), Some(python.as_path()));
    assert_eq!(rows[0].selectable(), None);
    let hint = rows[0].unavailable.as_ref().unwrap();
    assert_eq!(hint.reason, "broken: interpreter link missing");
    assert_eq!(hint.repair, "python3 -m venv --clear .venv");
    assert_eq!(
        rows.iter().find_map(Interpreter::selectable),
        Some(fallback.as_path())
    );

    fs::write(root.join(".venv/pyvenv.cfg"), "uv = 0.8.9\n").unwrap();
    let rows = project_rows(root, None);
    assert_eq!(rows[0].unavailable.as_ref().unwrap().repair, "uv sync");
}

struct PoetryFixture {
    project: tempfile::TempDir,
    bin: tempfile::TempDir,
    environment: tempfile::TempDir,
}

impl PoetryFixture {
    fn new() -> Self {
        let fixture = Self {
            project: tempfile::tempdir().unwrap(),
            bin: tempfile::tempdir().unwrap(),
            environment: tempfile::tempdir().unwrap(),
        };
        let root = fixture.project.path();
        fs::write(root.join("poetry.lock"), "").unwrap();
        fs::write(
            root.join("environment"),
            fixture.environment.path().as_os_str().as_encoded_bytes(),
        )
        .unwrap();
        executable(
            &fixture.bin.path().join("poetry"),
            "#!/bin/sh\n[ \"$*\" = 'env info --path' ] || exit 1\nprintf 'run\\n' >> calls\n/bin/cat environment\n",
        );
        fixture
    }

    fn query(&self, probe: &mut PoetryProbe, trusted: bool) -> Option<PathBuf> {
        probe
            .environment(
                self.project.path(),
                trusted,
                self.bin.path().as_os_str(),
                &AtomicBool::new(false),
            )
            .unwrap()
    }
}

#[test]
fn the_poetry_probe_refuses_an_untrusted_folder() {
    let fixture = PoetryFixture::new();
    let mut probe = PoetryProbe::default();
    assert_eq!(fixture.query(&mut probe, false), None);
    assert!(!fixture.project.path().join("calls").exists());
    assert_eq!(
        fixture.query(&mut probe, true).as_deref(),
        Some(fixture.environment.path())
    );
    assert_eq!(fixture.query(&mut probe, false), None);
}

#[test]
fn the_poetry_probe_is_cached_by_lock_mtime() {
    let fixture = PoetryFixture::new();
    let root = fixture.project.path();
    let mut probe = PoetryProbe::default();
    let environment = Some(fixture.environment.path().to_owned());
    assert_eq!(fixture.query(&mut probe, true), environment);
    assert_eq!(fixture.query(&mut probe, true), environment);
    assert_eq!(fs::read_to_string(root.join("calls")).unwrap(), "run\n");
    let lock = fs::File::open(root.join("poetry.lock")).unwrap();
    lock.set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000))
        .unwrap();
    assert_eq!(fixture.query(&mut probe, true), environment);
    assert_eq!(
        fs::read_to_string(root.join("calls")).unwrap(),
        "run\nrun\n"
    );
}

#[test]
fn poetry_without_a_lock_requires_a_poetry_table() {
    let fixture = PoetryFixture::new();
    let root = fixture.project.path();
    fs::remove_file(root.join("poetry.lock")).unwrap();
    fs::write(
        root.join("pyproject.toml"),
        "[project]\ndescription = '''\n[tool.poetry]\n'''\n",
    )
    .unwrap();
    let mut probe = PoetryProbe::default();
    assert_eq!(fixture.query(&mut probe, true), None);
    assert!(!root.join("calls").exists());
    fs::write(
        root.join("pyproject.toml"),
        "[tool . poetry] # project settings\n",
    )
    .unwrap();
    assert_eq!(
        fixture.query(&mut probe, true).as_deref(),
        Some(fixture.environment.path())
    );
}

#[test]
fn the_store_round_trips_by_path_key() {
    let app_data = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let interpreter = python_at(&project.path().join(".venv"));
    let root = project.path();
    assert_eq!(store::load(app_data.path(), root).unwrap(), None);
    store::save(app_data.path(), root, &interpreter).unwrap();
    assert_eq!(
        store::load(app_data.path(), root).unwrap(),
        Some(interpreter)
    );
    assert_eq!(store::load(app_data.path(), other.path()).unwrap(), None);
    let key = tempest_project::path_key(&root.canonicalize().unwrap());
    assert!(
        app_data
            .path()
            .join("python/v1")
            .join(format!("{key}.json"))
            .is_file()
    );
}

#[test]
fn install_commands_follow_the_manager() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let python = python_at(&root.join(".venv"));
    assert_eq!(tools::manager(root), Manager::Pip);
    fs::write(root.join("poetry.lock"), "").unwrap();
    assert_eq!(tools::manager(root), Manager::Poetry);
    assert_eq!(
        install_command(tools::manager(root), "ruff", root, &python),
        "poetry add --group dev ruff"
    );
    fs::write(root.join("uv.lock"), "").unwrap();
    assert_eq!(tools::manager(root), Manager::Uv);
    assert_eq!(
        install_command(tools::manager(root), "basedpyright", root, &python),
        "uv add --dev basedpyright"
    );
    fs::write(root.join(".venv/pyvenv.cfg"), "uv = 0.8.9\n").unwrap();
    assert_eq!(
        install_command(tools::manager(root), "pytest", root, &python),
        "uv pip install --python .venv/bin/python pytest"
    );
}

#[test]
fn the_pip_command_targets_the_selected_interpreter() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    python_at(&root.join(".venv"));
    let selected = python_at(&root.join("selected env"));
    assert_eq!(
        install_command(Manager::Pip, "debugpy", root, &selected),
        "'selected env/bin/python' -m pip install debugpy"
    );
    fs::write(root.join("selected env/pyvenv.cfg"), "uv = 0.8.9\n").unwrap();
    assert_eq!(
        install_command(Manager::Pip, "debugpy", root, &selected),
        "uv pip install --python 'selected env/bin/python' debugpy"
    );
    let shim = root.join("local-python");
    executable(&shim, "#!/bin/sh\nexit 77\n");
    assert_eq!(
        install_command(Manager::Pip, "debugpy", root, &shim),
        "./local-python -m pip install debugpy"
    );
}

#[test]
fn debugpy_and_pytest_are_found_in_site_packages() {
    let project = tempfile::tempdir().unwrap();
    let environment = project.path().join(".venv");
    let python = python_at(&environment);
    let packages = environment.join("lib/python3.12/site-packages");
    fs::create_dir_all(packages.join("debugpy")).unwrap();
    fs::create_dir(packages.join("pytest-8.4.1.dist-info")).unwrap();
    assert!(!has_module(&python, "debugpy"));
    fs::write(packages.join("debugpy/__init__.py"), "").unwrap();
    assert!(has_module(&python, "debugpy"));
    assert!(has_module(&python, "pytest"));
    assert!(!has_module(&python, "not_installed"));
    fs::create_dir_all(project.path().join("other/debugpy")).unwrap();
    let other = python_at(&project.path().join("other"));
    assert!(!has_module(&other, "debugpy"));
}

#[test]
fn paths_are_project_relative_under_a_symlinked_root() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    let python = python_at(&root.join(".venv"));
    let alias = dir.path().join("alias");
    symlink(&root, &alias).unwrap();
    let relative = Path::new(".venv/bin/python");
    let alias_python = alias.join(relative);
    assert_eq!(project_relative(&alias, &python), relative);
    assert_eq!(project_relative(&root, &alias_python), relative);
    let rows = interpreters(&alias, Some(&python), None, None, OsStr::new("/dev/null"));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].selectable(), Some(python.as_path()));
    assert_eq!(
        install_command(Manager::Pip, "ruff", &alias, &python),
        ".venv/bin/python -m pip install ruff"
    );
}
