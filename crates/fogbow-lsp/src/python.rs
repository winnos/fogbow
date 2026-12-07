//! Discovery and configuration for the Python language server.
use crate::{
    discovery::{Discovery, Found},
    lifecycle::Options,
    web::{self, ServerKind},
};
use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

pub const EXECUTABLE: &str = "basedpyright-langserver";
pub const MISSING: &str = "basedpyright-langserver is not installed";
pub const TRUST_REQUIRED: &str = "Python language server requires a trusted folder";
pub const RUFF_EXECUTABLE: &str = "ruff";
pub const RUFF_MISSING: &str = "Ruff is not installed";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Configuration {
    pub interpreter: Option<PathBuf>,
    pub ruff_enabled: bool,
}

pub fn discover(root: &Path, env_bin: Option<&Path>, trusted: bool, path: &OsStr) -> Discovery {
    if !trusted {
        return Discovery::NotFound(TRUST_REQUIRED.into());
    }
    discover_tool(root, env_bin, trusted, path, EXECUTABLE, MISSING)
}

pub fn discover_ruff(
    root: &Path,
    env_bin: Option<&Path>,
    trusted: bool,
    path: &OsStr,
) -> Discovery {
    discover_tool(root, env_bin, trusted, path, RUFF_EXECUTABLE, RUFF_MISSING)
}

fn discover_tool(
    root: &Path,
    env_bin: Option<&Path>,
    trusted: bool,
    path: &OsStr,
    executable_name: &str,
    missing: &str,
) -> Discovery {
    let Ok(root) = root.canonicalize() else {
        return Discovery::NotFound("Project folder is unavailable".into());
    };
    let locals = [root.join(".venv/bin"), root.join("venv/bin")];
    let directories = if trusted {
        env_bin
            .map(|bin| root.join(bin))
            .into_iter()
            .chain(locals)
            .collect()
    } else {
        Vec::new()
    };
    let path = if trusted {
        path.to_owned()
    } else {
        crate::discovery::external_path(&root, path)
    };
    let command = directories
        .into_iter()
        .chain(std::env::split_paths(&path).filter(|entry| trusted || entry.is_absolute()))
        .find_map(|directory| {
            let command = executable(root.join(directory).join(executable_name))?;
            if trusted {
                return Some(command);
            }
            command
                .canonicalize()
                .ok()
                .filter(|path| !path.starts_with(&root))
        });
    command.map_or_else(
        || Discovery::NotFound(missing.into()),
        |command| {
            Discovery::Found(Found {
                command,
                tsserver_path: None,
                forced_tsserver_path: None,
            })
        },
    )
}

fn executable(path: PathBuf) -> Option<PathBuf> {
    let metadata = path.metadata().ok()?;
    if !metadata.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return None;
        }
    }
    Some(path)
}

pub fn options(
    root: PathBuf,
    uri: String,
    trusted: bool,
    configuration: &Configuration,
    project_has_config: bool,
) -> Options {
    let settings = settings(trusted, configuration, project_has_config);
    let mut options = web::options(ServerKind::Python, root, uri, trusted);
    options.settings = Some(settings);
    options.direct_args = Some(vec!["--stdio".into()]);
    options
}

pub(crate) fn default_settings() -> Value {
    json!({"basedpyright": {"analysis": {"diagnosticMode": "openFilesOnly"}}, "python": {}})
}

fn settings(trusted: bool, configuration: &Configuration, project_has_config: bool) -> Value {
    let mut settings = default_settings();
    if trusted
        && let Some(interpreter) = configuration.interpreter.as_deref().and_then(Path::to_str)
    {
        settings["python"]["pythonPath"] = json!(interpreter);
    }
    if trusted && !project_has_config {
        let analysis = &mut settings["basedpyright"]["analysis"];
        analysis["typeCheckingMode"] = json!("standard");
        if configuration.ruff_enabled {
            analysis["diagnosticSeverityOverrides"] =
                json!({"reportUnusedImport": "none", "reportUnusedVariable": "none"});
        }
    }
    settings
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    fn server(bin: &Path) -> PathBuf {
        fs::create_dir_all(bin).unwrap();
        let path = bin.join(EXECUTABLE);
        fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path.canonicalize().unwrap()
    }

    fn found(discovery: Discovery) -> PathBuf {
        match discovery {
            Discovery::Found(found) => found.command.canonicalize().unwrap(),
            Discovery::NotFound(reason) => panic!("{reason}"),
        }
    }

    #[test]
    fn the_selected_environment_wins_over_path() {
        let root = tempfile::tempdir().unwrap();
        let path = tempfile::tempdir().unwrap();
        let env_bin = root.path().join("env/bin");
        let selected = server(&env_bin);
        let dot_venv = server(&root.path().join(".venv/bin"));
        let fallback = server(path.path());
        assert_eq!(
            found(discover(
                root.path(),
                Some(&env_bin),
                true,
                path.path().as_os_str()
            )),
            selected
        );
        fs::remove_file(selected).unwrap();
        assert_eq!(
            found(discover(
                root.path(),
                Some(&env_bin),
                true,
                path.path().as_os_str()
            )),
            dot_venv
        );
        fs::remove_file(dot_venv).unwrap();
        assert_eq!(
            found(discover(
                root.path(),
                Some(&env_bin),
                true,
                path.path().as_os_str()
            )),
            fallback
        );
    }

    #[test]
    fn dot_venv_then_venv_then_path_without_a_selection() {
        let root = tempfile::tempdir().unwrap();
        let path = tempfile::tempdir().unwrap();
        let dot = server(&root.path().join(".venv/bin"));
        let venv = server(&root.path().join("venv/bin"));
        let external = server(path.path());
        let discover = || found(discover(root.path(), None, true, path.path().as_os_str()));
        assert_eq!(discover(), dot);
        fs::remove_file(dot).unwrap();
        assert_eq!(discover(), venv);
        fs::remove_file(venv).unwrap();
        assert_eq!(discover(), external);
    }

    #[test]
    fn an_untrusted_folder_does_not_use_a_path_or_environment_install() {
        let root = tempfile::tempdir().unwrap();
        let path = tempfile::tempdir().unwrap();
        let env_bin = root.path().join(".venv/bin");
        server(&env_bin);
        server(path.path());
        assert_eq!(
            discover(root.path(), Some(&env_bin), false, path.path().as_os_str()),
            Discovery::NotFound(TRUST_REQUIRED.into())
        );
    }

    #[test]
    fn an_untrusted_folder_passes_no_interpreter() {
        let root = tempfile::tempdir().unwrap();
        let configuration = Configuration {
            interpreter: Some(root.path().join(".venv/bin/python")),
            ruff_enabled: true,
        };
        let settings = settings(false, &configuration, false);
        assert!(settings["python"].get("pythonPath").is_none());
    }

    #[test]
    fn discovery_does_not_need_node() {
        let root = tempfile::tempdir().unwrap();
        let path = tempfile::tempdir().unwrap();
        let external = server(path.path());
        assert_eq!(
            found(web::discover(
                ServerKind::Python,
                root.path(),
                true,
                path.path().as_os_str()
            )),
            external
        );
    }

    #[test]
    fn missing_executable_has_a_distinct_reason() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(
            discover(root.path(), None, true, OsStr::new("")),
            Discovery::NotFound(MISSING.into())
        );
    }

    #[test]
    fn settings_keep_the_environment_path_and_apply_default_analysis() {
        let root = tempfile::tempdir().unwrap();
        let interpreter = root.path().join(".venv/bin/python");
        fs::create_dir_all(interpreter.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink("/usr/bin/python3", &interpreter).unwrap();
        let config = Configuration {
            interpreter: Some(interpreter.clone()),
            ruff_enabled: true,
        };
        let settings = settings(true, &config, false);
        assert_eq!(settings["python"]["pythonPath"], json!(interpreter));
        assert_eq!(
            settings["basedpyright"]["analysis"],
            json!({
                "typeCheckingMode": "standard",
                "diagnosticMode": "openFilesOnly",
                "diagnosticSeverityOverrides": {"reportUnusedImport": "none", "reportUnusedVariable": "none"}
            })
        );
    }

    #[test]
    fn the_project_config_and_ruff_toggle_control_analysis_defaults() {
        let config = Configuration {
            ruff_enabled: true,
            ..Configuration::default()
        };
        assert_eq!(
            settings(true, &config, true)["basedpyright"]["analysis"],
            json!({"diagnosticMode": "openFilesOnly"})
        );
        assert_eq!(
            settings(true, &Configuration::default(), false)["basedpyright"]["analysis"],
            json!({"diagnosticMode": "openFilesOnly", "typeCheckingMode": "standard"})
        );
    }

    #[test]
    fn ruff_is_found_in_the_environment_then_on_path() {
        let root = tempfile::tempdir().unwrap();
        let path = tempfile::tempdir().unwrap();
        let local = root.path().join("chosen/bin");
        let ruff = |bin: &Path| {
            let from = server(bin);
            let to = from.with_file_name(RUFF_EXECUTABLE);
            fs::rename(from, &to).unwrap();
            to
        };
        let local_ruff = ruff(&local);
        let external_ruff = ruff(path.path());
        let discover = || discover_ruff(root.path(), Some(&local), true, path.path().as_os_str());
        assert_eq!(found(discover()), local_ruff);
        fs::remove_file(local_ruff).unwrap();
        assert_eq!(found(discover()), external_ruff);
    }

    #[test]
    fn untrusted_ruff_skips_local_path_entries_and_symlinks_into_the_project() {
        let root = tempfile::tempdir().unwrap();
        let alias = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        let local = root.path().join(".venv/bin");
        let local_server = server(&local);
        let local_ruff = local_server.with_file_name(RUFF_EXECUTABLE);
        fs::rename(local_server, &local_ruff).unwrap();
        std::os::unix::fs::symlink(&local_ruff, alias.path().join(RUFF_EXECUTABLE)).unwrap();
        let external_server = server(external.path());
        let external_ruff = external_server.with_file_name(RUFF_EXECUTABLE);
        fs::rename(external_server, &external_ruff).unwrap();
        let path = std::env::join_paths([
            Path::new(".venv/bin"),
            &local,
            alias.path(),
            external.path(),
        ])
        .unwrap();
        let discover = || discover_ruff(root.path(), Some(&local), false, &path);
        assert_eq!(found(discover()), external_ruff);
        fs::remove_file(external_ruff).unwrap();
        assert_eq!(discover(), Discovery::NotFound(RUFF_MISSING.into()));
    }

    #[test]
    fn ruff_is_launched_with_the_recorded_arguments() {
        for trusted in [true, false] {
            let options = web::options(
                ServerKind::Ruff,
                PathBuf::from("/repo"),
                "file:///repo".into(),
                trusted,
            );
            assert_eq!(options.direct_args, Some(vec!["server".into()]));
            assert_eq!(options.external_launch, !trusted);
        }
    }
}

#[cfg(all(test, unix))]
#[test]
fn a_selected_conda_environment_falls_back_to_the_project_dot_venv() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let root = tempfile::tempdir().unwrap();
    let conda = tempfile::tempdir().unwrap();
    let path = tempfile::tempdir().unwrap();
    let bin = root.path().join(".venv/bin");
    fs::create_dir_all(&bin).unwrap();
    for (discover, executable) in [
        (
            discover as fn(&Path, Option<&Path>, bool, &OsStr) -> Discovery,
            EXECUTABLE,
        ),
        (discover_ruff, RUFF_EXECUTABLE),
    ] {
        let local = bin.join(executable);
        for command in [&local, &path.path().join(executable)] {
            fs::write(command, "#!/bin/sh\nexit 0\n").unwrap();
            fs::set_permissions(command, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let Discovery::Found(found) = discover(
            root.path(),
            Some(&conda.path().join("bin")),
            true,
            path.path().as_os_str(),
        ) else {
            panic!("expected {executable} in the project .venv");
        };
        assert_eq!(
            found.command.canonicalize().unwrap(),
            local.canonicalize().unwrap()
        );
    }
}
