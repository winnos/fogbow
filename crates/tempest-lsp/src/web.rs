//! Discovery and session settings for the web language servers.

use crate::{
    capabilities,
    discovery::{Discovery, Found, external_node, external_path},
    lifecycle::{Connection, Options},
    rpc::{Error, Router},
};
use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

pub const TAILWIND_CLASS_ATTRIBUTES: &[&str] = &["class", "className", "ngClass", "class:list"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ServerKind {
    Css,
    Html,
    Tailwind,
    Vue,
    Angular,
    Svelte,
    Python,
    Ruff,
    #[cfg(unix)]
    Rust,
}

impl ServerKind {
    fn executable_name(self) -> &'static str {
        match self {
            Self::Css => "vscode-css-language-server",
            Self::Html => "vscode-html-language-server",
            Self::Tailwind => "tailwindcss-language-server",
            Self::Vue => "vue-language-server",
            Self::Angular => "ngserver",
            Self::Svelte => "svelteserver",
            Self::Python => crate::python::EXECUTABLE,
            Self::Ruff => crate::python::RUFF_EXECUTABLE,
            #[cfg(unix)]
            Self::Rust => "rust-analyzer",
        }
    }

    pub fn missing_reason(self) -> &'static str {
        match self {
            Self::Css => {
                "CSS language server is not installed. Run `npm i -g vscode-langservers-extracted`"
            }
            Self::Html => {
                "HTML language server is not installed. Run `npm i -g vscode-langservers-extracted`"
            }
            Self::Tailwind => "Tailwind CSS language server is not installed in the project",
            Self::Vue | Self::Angular | Self::Svelte => crate::framework::missing_reason(self),
            Self::Python => crate::python::MISSING,
            Self::Ruff => crate::python::RUFF_MISSING,
            #[cfg(unix)]
            Self::Rust => crate::rust::MISSING,
        }
    }
}

pub fn discover(kind: ServerKind, root: &Path, trusted: bool, path: &OsStr) -> Discovery {
    #[cfg(unix)]
    if kind == ServerKind::Rust {
        return crate::rust::discover(root, trusted, path, &crate::rust::Settings::default());
    }
    if kind == ServerKind::Tailwind && !trusted {
        return Discovery::NotFound(
            "Tailwind CSS language server requires a trusted folder".into(),
        );
    }
    if !trusted && let Some(name) = crate::framework::name(kind) {
        return Discovery::NotFound(format!("{name} language server requires a trusted folder"));
    }
    if kind == ServerKind::Python {
        return crate::python::discover(root, None, trusted, path);
    }
    if kind == ServerKind::Ruff {
        return crate::python::discover_ruff(root, None, trusted, path);
    }
    let Ok(root) = root.canonicalize() else {
        return Discovery::NotFound("Project folder is unavailable".into());
    };
    let directories = || {
        std::env::split_paths(path)
            .filter(|dir| trusted || dir.is_absolute())
            .map(|dir| root.join(dir))
    };
    let has_node = if trusted {
        directories().any(|dir| executable(&dir.join("node")).is_some())
    } else {
        external_node(&root, &external_path(&root, path)).is_some()
    };
    if !has_node {
        return Discovery::NotFound("Node.js is not on PATH".into());
    }

    if kind == ServerKind::Tailwind {
        return local_tailwind_server(&root)
            .map_or_else(|| Discovery::NotFound(kind.missing_reason().into()), found);
    }
    let name = kind.executable_name();
    if trusted && let Some(command) = executable(&root.join("node_modules/.bin").join(name)) {
        if kind == ServerKind::Vue {
            return vue_discovery(&root, command);
        }
        return found(command);
    }
    let mut reason = kind.missing_reason();
    if kind != ServerKind::Tailwind {
        for dir in directories().filter_map(|dir| dir.canonicalize().ok()) {
            let Some(command) = executable(&dir.join(name)) else {
                continue;
            };
            if !trusted && (dir.starts_with(&root) || command.starts_with(&root)) {
                reason = "The PATH language server is inside the untrusted folder";
                continue;
            }
            if kind == ServerKind::Vue {
                return vue_discovery(&root, command);
            }
            return found(command);
        }
    }
    Discovery::NotFound(reason.into())
}

/// Resolve the project's installed Tailwind binary, including npm's .bin link.
pub fn local_tailwind_server(root: &Path) -> Option<PathBuf> {
    let root = root.canonicalize().ok()?;
    executable(&root.join("node_modules/.bin/tailwindcss-language-server"))
        .filter(|path| path.starts_with(root))
}

fn executable(path: &Path) -> Option<PathBuf> {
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
    path.canonicalize().ok()
}

fn found(command: PathBuf) -> Discovery {
    Discovery::Found(Found {
        command,
        tsserver_path: None,
        forced_tsserver_path: None,
    })
}

pub fn install_hint(kind: ServerKind) -> Option<&'static str> {
    #[cfg(unix)]
    if kind == ServerKind::Rust {
        return Some(kind.missing_reason());
    }
    crate::framework::name(kind).map(|_| kind.missing_reason())
}

fn vue_discovery(root: &Path, command: PathBuf) -> Discovery {
    if crate::framework::vue_tsdk(root, Some(&command)).is_some() {
        found(command)
    } else {
        Discovery::NotFound(
            "Vue language server needs TypeScript in the project. Run `npm i -D typescript`".into(),
        )
    }
}

/// Use the same root and trust decision as discovery.
pub fn options(kind: ServerKind, root: PathBuf, root_uri: String, trusted: bool) -> Options {
    #[cfg(unix)]
    if kind == ServerKind::Rust {
        return crate::rust::options(root, root_uri, &crate::rust::Settings::default(), true);
    }
    let mut options = Options::new(root, root_uri);
    options.initialization_options = Some(initialization_options(kind));
    options.settings = Some(settings(kind));
    options.client_capabilities = Some(json!({"workspace": {"configuration": true}}));
    options.external_launch = !trusted;
    if kind == ServerKind::Ruff {
        options.direct_args = Some(vec!["server".into()]);
    }
    if trusted {
        crate::framework::apply_launch_options(kind, None, &mut options);
    }
    options
}

pub fn initialization_options(kind: ServerKind) -> Value {
    match kind {
        ServerKind::Css | ServerKind::Html => json!({"provideFormatter": true}),
        ServerKind::Tailwind => json!({}),
        ServerKind::Vue | ServerKind::Angular | ServerKind::Svelte => json!({}),
        ServerKind::Python => json!({}),
        ServerKind::Ruff => json!({}),
        #[cfg(unix)]
        ServerKind::Rust => crate::rust::configuration(&crate::rust::Settings::default(), true),
    }
}

pub fn settings(kind: ServerKind) -> Value {
    settings_for(kind, None)
}

pub fn validation_settings(kind: ServerKind, enabled: bool) -> Value {
    settings_for(kind, Some(enabled))
}

fn settings_for(kind: ServerKind, validate: Option<bool>) -> Value {
    let enabled = validate.unwrap_or(true);
    match kind {
        ServerKind::Css => json!({
            "css": {"validate": enabled},
            "scss": {"validate": enabled},
            "less": {"validate": enabled},
        }),
        // The HTML server passes the CSS section to its embedded style validator.
        ServerKind::Html => json!({
            "html": {"validate": {"styles": enabled, "scripts": enabled}},
            "css": {"validate": enabled},
        }),
        ServerKind::Tailwind => {
            let mut settings = json!({
                "tailwindCSS": {"classAttributes": TAILWIND_CLASS_ATTRIBUTES},
                "editor": {"tabSize": 2},
            });
            if let Some(validate) = validate {
                settings["tailwindCSS"]["validate"] = Value::Bool(validate);
            }
            settings
        }
        ServerKind::Vue | ServerKind::Angular | ServerKind::Svelte => json!({}),
        ServerKind::Python => crate::python::default_settings(),
        ServerKind::Ruff => json!({}),
        #[cfg(unix)]
        ServerKind::Rust => crate::rust::settings(&crate::rust::Settings::default(), enabled),
    }
}

pub(crate) fn initialize_params(options: &Options, default_init: Value) -> Value {
    let mut capabilities = capabilities::client();
    if let Some(overlay) = &options.client_capabilities {
        overlay_capabilities(&mut capabilities, overlay);
    }
    let name = options.root.file_name().unwrap_or(options.root.as_os_str());
    json!({
        "processId": std::process::id(), "rootUri": options.root_uri,
        "workspaceFolders": [{"uri": options.root_uri, "name": name.to_string_lossy()}],
        "capabilities": capabilities,
        "initializationOptions": options.initialization_options.as_ref().unwrap_or(&default_init),
    })
}

fn overlay_capabilities(base: &mut Value, overlay: &Value) {
    if let (Some(base), Some(overlay)) = (base.as_object_mut(), overlay.as_object()) {
        for (key, value) in overlay {
            overlay_capabilities(base.entry(key).or_insert(Value::Null), value);
        }
    } else {
        *base = overlay.clone();
    }
}

pub(crate) fn register_requests(router: &Router, settings: Option<&Value>) {
    let Some(settings) = settings.cloned() else {
        return;
    };
    register_configuration(router, settings);
    for method in ["client/registerCapability", "client/unregisterCapability"] {
        router.register_request_handler(method, |_| Ok(Value::Null));
    }
}

fn register_configuration(router: &Router, settings: Value) {
    router.register_request_handler("workspace/configuration", move |params| {
        let sections = params["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|item| {
                item["section"]
                    .as_str()
                    .and_then(|section| section.split('.').try_fold(&settings, Value::get))
                    .cloned()
                    .unwrap_or(Value::Null)
            })
            .collect();
        Ok(Value::Array(sections))
    });
}

pub async fn configure(connection: &Connection, settings: &Value) -> Result<(), Error> {
    register_configuration(&connection.router, settings.clone());
    connection
        .router
        .notify(
            "workspace/didChangeConfiguration",
            json!({"settings": settings}),
        )
        .await
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    fn fake_executable(path: PathBuf) -> PathBuf {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path.canonicalize().unwrap()
    }

    #[test]
    fn web_discovery_prefers_trusted_local_server_to_path() {
        let root = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        fake_executable(external.path().join("node"));
        let path_server = fake_executable(external.path().join("vscode-css-language-server"));
        let local_server = fake_executable(
            root.path()
                .join("node_modules/.bin/vscode-css-language-server"),
        );
        let path = external.path().as_os_str();
        assert_eq!(
            discover(ServerKind::Css, root.path(), true, path),
            found(local_server.clone())
        );
        fs::remove_file(local_server).unwrap();
        assert_eq!(
            discover(ServerKind::Css, root.path(), true, path),
            found(path_server)
        );
    }

    #[test]
    fn web_discovery_skips_untrusted_local_server_and_project_path_entries() {
        let root = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        let name = "vscode-html-language-server";
        fake_executable(external.path().join("node"));
        fake_executable(root.path().join("node_modules/.bin").join(name));
        let tools = root.path().join("tools");
        let project_server = fake_executable(tools.join(name));
        let external_server = external.path().join(name);
        std::os::unix::fs::symlink(project_server, &external_server).unwrap();
        let path = std::env::join_paths([&tools, external.path()]).unwrap();
        assert_eq!(
            discover(ServerKind::Html, root.path(), false, &path),
            Discovery::NotFound("The PATH language server is inside the untrusted folder".into()),
        );
        fs::remove_file(external_server).unwrap();
        let external_server = fake_executable(external.path().join(name));
        assert_eq!(
            discover(ServerKind::Html, root.path(), false, &path),
            found(external_server)
        );
    }

    #[test]
    fn web_discovery_reports_missing_node_and_install_hints() {
        let root = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        let path = external.path().as_os_str();
        assert_eq!(
            discover(ServerKind::Css, root.path(), true, path),
            Discovery::NotFound("Node.js is not on PATH".into())
        );
        fake_executable(external.path().join("node"));
        for (kind, name) in [(ServerKind::Css, "CSS"), (ServerKind::Html, "HTML")] {
            assert_eq!(
                discover(kind, root.path(), true, path),
                Discovery::NotFound(format!(
                    "{name} language server is not installed. Run `npm i -g vscode-langservers-extracted`"
                )),
            );
        }
        fake_executable(
            root.path()
                .join("node_modules/.bin/vscode-css-language-server"),
        );
        assert_eq!(
            discover(ServerKind::Css, root.path(), false, path),
            Discovery::NotFound(
                "CSS language server is not installed. Run `npm i -g vscode-langservers-extracted`"
                    .into()
            ),
        );
    }

    #[test]
    fn web_discovery_tailwind_requires_trust_and_a_project_install() {
        let root = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        fake_executable(external.path().join("node"));
        fake_executable(external.path().join("tailwindcss-language-server"));
        let path = external.path().as_os_str();
        assert_eq!(
            discover(ServerKind::Tailwind, root.path(), true, path),
            Discovery::NotFound(
                "Tailwind CSS language server is not installed in the project".into()
            ),
        );
        let local = fake_executable(
            root.path()
                .join("node_modules/.bin/tailwindcss-language-server"),
        );
        assert_eq!(
            discover(ServerKind::Tailwind, root.path(), true, path),
            found(local)
        );
        assert_eq!(
            discover(ServerKind::Tailwind, root.path(), false, path),
            Discovery::NotFound("Tailwind CSS language server requires a trusted folder".into()),
        );
        let local = root
            .path()
            .join("node_modules/.bin/tailwindcss-language-server");
        fs::remove_file(&local).unwrap();
        std::os::unix::fs::symlink(external.path().join("tailwindcss-language-server"), &local)
            .unwrap();
        assert!(local_tailwind_server(root.path()).is_none());
    }
}
