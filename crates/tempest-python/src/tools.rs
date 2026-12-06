use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::detect::{project_relative, venv_value};

pub(crate) const UV_SYNC: &str = "uv sync";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Manager {
    Uv,
    Poetry,
    Pip,
}

pub fn manager(root: &Path) -> Manager {
    if root.join("uv.lock").is_file() {
        Manager::Uv
    } else if root.join("poetry.lock").is_file() {
        Manager::Poetry
    } else {
        Manager::Pip
    }
}

pub fn install_command(manager: Manager, package: &str, root: &Path, interpreter: &Path) -> String {
    let package = shell_word(Path::new(package));
    let relative = project_relative(root, interpreter);
    let target = if relative.components().count() == 1 && relative.is_relative() {
        shell_word(&Path::new(".").join(relative))
    } else {
        shell_word(relative)
    };
    if environment(interpreter).is_some_and(|directory| venv_value(directory, "uv").is_some()) {
        return format!("uv pip install --python {target} {package}");
    }
    match manager {
        Manager::Uv => format!("uv add --dev {package}"),
        Manager::Poetry => format!("poetry add --group dev {package}"),
        Manager::Pip => format!("{target} -m pip install {package}"),
    }
}

pub fn has_module(interpreter: &Path, name: &str) -> bool {
    module_path(interpreter, name).is_some()
}

pub fn module_path(interpreter: &Path, name: &str) -> Option<PathBuf> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    {
        return None;
    }
    let lib = fs::read_dir(environment(interpreter)?.join("lib")).ok()?;
    lib.flatten().find_map(|version| {
        if !version.file_name().to_str().is_some_and(|name| {
            name.strip_prefix("python3.")
                .is_some_and(|minor| minor.parse::<u32>().is_ok())
        }) {
            return None;
        }
        let packages = version.path().join("site-packages");
        let module = packages.join(name);
        if module.join("__init__.py").is_file() {
            return Some(module);
        }
        fs::read_dir(packages)
            .into_iter()
            .flatten()
            .flatten()
            .find(|entry| {
                entry.file_name().to_str().is_some_and(|directory| {
                    directory
                        .strip_suffix(".dist-info")
                        .and_then(|stem| stem.split_once('-'))
                        .is_some_and(|(package, version)| package == name && !version.is_empty())
                }) && entry.path().is_dir()
            })
            .map(|entry| entry.path())
    })
}

fn environment(interpreter: &Path) -> Option<&Path> {
    interpreter.parent()?.parent()
}

pub(crate) fn shell_word(path: &Path) -> String {
    let word = path.to_string_lossy();
    if !word.is_empty()
        && word
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_./-".contains(&byte))
    {
        word.into_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

pub fn has_language_server_config(root: &Path) -> bool {
    if root.join("pyrightconfig.json").is_file() {
        return true;
    }
    let Ok(bytes) = tempest_project::read_bounded(&root.join("pyproject.toml"), 1024 * 1024) else {
        return false;
    };
    std::str::from_utf8(&bytes)
        .ok()
        .and_then(|source| toml::from_str::<toml::Table>(source).ok())
        .is_some_and(|config| {
            config
                .get("tool")
                .and_then(toml::Value::as_table)
                .is_some_and(|tool| {
                    ["basedpyright", "pyright"]
                        .into_iter()
                        .any(|name| tool.get(name).is_some_and(toml::Value::is_table))
                })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_config_owns_language_server_analysis_settings() {
        let root = tempfile::tempdir().unwrap();
        let pyproject = root.path().join("pyproject.toml");
        fs::write(&pyproject, "[project]\nname = 'sample'\n[tool.ruff]\n").unwrap();
        assert!(!has_language_server_config(root.path()));
        for name in ["pyright", "basedpyright"] {
            fs::write(
                &pyproject,
                format!("[tool.{name}]\ntypeCheckingMode = 'strict'\n"),
            )
            .unwrap();
            assert!(has_language_server_config(root.path()));
        }
        fs::remove_file(pyproject).unwrap();
        fs::write(root.path().join("pyrightconfig.json"), "{}").unwrap();
        assert!(has_language_server_config(root.path()));
    }
}
