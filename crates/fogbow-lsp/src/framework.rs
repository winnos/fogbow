//! Paths and initialization options for framework servers installed by the user.

use crate::{discovery::Discovery, lifecycle::Options, web::ServerKind};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

const VUE_SERVER: &str = "@vue/language-server";
const VUE_PLUGIN: &str = "@vue/typescript-plugin";

pub fn name(kind: ServerKind) -> Option<&'static str> {
    match kind {
        ServerKind::Vue => Some("Vue"),
        ServerKind::Angular => Some("Angular"),
        ServerKind::Svelte => Some("Svelte"),
        _ => None,
    }
}

pub(crate) fn missing_reason(kind: ServerKind) -> &'static str {
    match kind {
        ServerKind::Vue => {
            "Vue language server is not installed. Run `npm i -D @vue/language-server @vue/typescript-plugin`"
        }
        ServerKind::Angular => {
            "Angular language server is not installed. Run `npm i -D @angular/language-server`"
        }
        ServerKind::Svelte => {
            "Svelte language server is not installed. Run `npm i -D svelte-language-server`"
        }
        _ => unreachable!("only framework kinds have framework install hints"),
    }
}

fn server_package(command: &Path, name: &str) -> Option<PathBuf> {
    command
        .ancestors()
        .find(|path| path.ends_with(name))
        .map(Path::to_owned)
}

fn nearby_modules(package: &Path) -> [PathBuf; 2] {
    // Both servers use scoped npm packages. Check their private dependency
    // directory before the directory that npm hoists their dependencies into.
    let hoisted = package.parent().and_then(Path::parent).unwrap_or(package);
    [package.join("node_modules"), hoisted.to_owned()]
}

fn installed_package(modules: &Path, name: &str) -> Option<PathBuf> {
    let modules = modules.canonicalize().ok()?;
    let package = modules.join(name).canonicalize().ok()?;
    (package.starts_with(modules) && package.join("package.json").is_file()).then_some(package)
}

fn local_command(root: &Path, executable: &str, command: &Path) -> bool {
    root.join("node_modules/.bin")
        .join(executable)
        .canonicalize()
        .is_ok_and(|local| local == command)
}

pub(crate) fn vue_tsdk(root: &Path, command: Option<&Path>) -> Option<PathBuf> {
    let find = |modules: PathBuf| {
        let sdk = modules.join("typescript/lib");
        sdk.join("tsserverlibrary.js").is_file().then_some(sdk)
    };
    find(root.join("node_modules")).or_else(|| {
        let command = command?;
        if local_command(root, "vue-language-server", command) {
            return None;
        }
        nearby_modules(&server_package(command, VUE_SERVER)?)
            .into_iter()
            .find_map(find)
    })
}

pub(crate) fn apply_launch_options(
    kind: ServerKind,
    command: Option<&Path>,
    options: &mut Options,
) {
    match kind {
        ServerKind::Vue => {
            if let Some(tsdk) = vue_tsdk(&options.root, command) {
                options.initialization_options = Some(json!({"typescript": {"tsdk": tsdk}}));
                // Volar 3.3 chooses the TypeScript module in its CLI before initialize.
                let mut arg = std::ffi::OsString::from("--tsdk=");
                arg.push(tsdk);
                options.launch_args = vec![arg];
            }
        }
        ServerKind::Angular => {
            let mut locations = options.root.join("node_modules").into_os_string();
            if let Some(package) = command
                .filter(|command| !local_command(&options.root, "ngserver", command))
                .and_then(|command| server_package(command, "@angular/language-server"))
            {
                locations.push(",");
                locations.push(package);
            }
            // ngserver reads each probe list from a single comma-separated argument.
            options.launch_args = vec![
                "--tsProbeLocations".into(),
                locations.clone(),
                "--ngProbeLocations".into(),
                locations,
            ];
        }
        _ => {}
    }
}

pub fn with_discovered_launch_options(
    kind: ServerKind,
    discovery: &Discovery,
    mut options: Options,
) -> Options {
    if !options.external_launch
        && name(kind).is_some()
        && let Discovery::Found(found) = discovery
    {
        apply_launch_options(kind, Some(&found.command), &mut options);
    }
    options
}

fn vue_plugin_package(root: &Path, command: &Path) -> Option<PathBuf> {
    let root = root.canonicalize().ok()?;
    let project = root.join("node_modules");
    let nearby = server_package(command, VUE_SERVER).map(|package| nearby_modules(&package));
    let mut nearby = nearby.into_iter().flatten();
    let project =
        || installed_package(&project, VUE_PLUGIN).filter(|plugin| plugin.starts_with(&root));
    let mut server = || nearby.find_map(|modules| installed_package(&modules, VUE_PLUGIN));
    if local_command(&root, "vue-language-server", command) {
        project().or_else(server)
    } else {
        server().or_else(project)
    }
}

pub fn vue_typescript_plugin(root: &Path, command: &Path) -> Option<Value> {
    let location = vue_plugin_package(root, command)?;
    Some(json!({"name": VUE_PLUGIN, "location": location, "languages": ["vue"]}))
}

pub fn vue_plugin_version_mismatch(root: &Path, command: &Path) -> Option<(String, String)> {
    let version = |package: PathBuf| {
        let manifest = fs::read(package.join("package.json")).ok()?;
        let value = serde_json::from_slice::<Value>(&manifest).ok()?;
        Some(value["version"].as_str()?.to_owned())
    };
    let server = version(server_package(command, VUE_SERVER)?)?;
    let plugin = version(vue_plugin_package(root, command)?)?;
    (server != plugin).then_some((server, plugin))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::web;
    use std::{
        ffi::OsStr,
        os::unix::fs::{PermissionsExt, symlink},
    };

    const FRAMEWORKS: [(ServerKind, &str, &str); 3] = [
        (
            ServerKind::Vue,
            "vue-language-server",
            "@vue/language-server",
        ),
        (ServerKind::Angular, "ngserver", "@angular/language-server"),
        (ServerKind::Svelte, "svelteserver", "svelte-language-server"),
    ];

    fn executable(path: &Path) -> PathBuf {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        path.canonicalize().unwrap()
    }

    fn tsdk(root: &Path) -> PathBuf {
        let sdk = root.join("node_modules/typescript/lib");
        fs::create_dir_all(&sdk).unwrap();
        fs::write(sdk.join("tsserverlibrary.js"), "").unwrap();
        sdk
    }

    fn local(root: &Path, binary: &str) -> PathBuf {
        executable(&root.join("node_modules/.bin").join(binary))
    }

    fn path_install(root: &Path, binary: &str, package: &str) -> PathBuf {
        let command = executable(
            &root
                .join("node_modules")
                .join(package)
                .join("bin/server.js"),
        );
        symlink(&command, root.join(binary)).unwrap();
        command
    }

    fn found(kind: ServerKind, root: &Path, path: &Path) -> crate::discovery::Found {
        match web::discover(kind, root, true, path.as_os_str()) {
            Discovery::Found(found) => found,
            other => panic!("Expected {kind:?} launcher: {other:?}"),
        }
    }

    fn package(root: &Path, name: &str, version: &str) -> PathBuf {
        let package = root.join("node_modules").join(name);
        fs::create_dir_all(&package).unwrap();
        fs::write(
            package.join("package.json"),
            json!({ "name": name, "version": version }).to_string(),
        )
        .unwrap();
        package.canonicalize().unwrap()
    }

    #[test]
    fn trusted_local_bin_wins_for_each_framework_kind() {
        let root = tempfile::tempdir().unwrap();
        let path = tempfile::tempdir().unwrap();
        executable(&path.path().join("node"));
        tsdk(root.path());
        for (kind, binary, package) in FRAMEWORKS {
            path_install(path.path(), binary, package);
            let command = local(root.path(), binary);
            assert_eq!(found(kind, root.path(), path.path()).command, command);
        }
    }

    #[test]
    fn trusted_path_install_is_used() {
        let root = tempfile::tempdir().unwrap();
        let path = tempfile::tempdir().unwrap();
        executable(&path.path().join("node"));
        tsdk(path.path());
        for (kind, binary, package) in FRAMEWORKS {
            let command = path_install(path.path(), binary, package);
            assert_eq!(found(kind, root.path(), path.path()).command, command);
        }
    }

    #[test]
    fn untrusted_folder_starts_no_framework_server() {
        for (kind, _, _) in FRAMEWORKS {
            let reason = format!(
                "{} language server requires a trusted folder",
                name(kind).unwrap()
            );
            assert_eq!(
                web::discover(kind, Path::new("/missing"), false, OsStr::new("")),
                Discovery::NotFound(reason)
            );
        }
    }

    #[test]
    fn missing_server_reason_carries_the_install_hint() {
        let root = tempfile::tempdir().unwrap();
        let path = tempfile::tempdir().unwrap();
        executable(&path.path().join("node"));
        for (kind, _, package) in FRAMEWORKS {
            let Discovery::NotFound(reason) =
                web::discover(kind, root.path(), true, path.path().as_os_str())
            else {
                panic!("Unexpected launcher");
            };
            assert!(reason.contains(&format!("npm i -D {package}")), "{reason}");
        }
    }

    #[test]
    fn angular_options_carry_the_probe_locations() {
        let root = tempfile::tempdir().unwrap();
        let path = tempfile::tempdir().unwrap();
        let kind = ServerKind::Angular;
        executable(&path.path().join("node"));
        let command = path_install(path.path(), "ngserver", "@angular/language-server");
        let discovery = web::discover(kind, root.path(), true, path.path().as_os_str());
        let options = web::options(kind, root.path().into(), "file:///test".into(), true);
        let modules = root.path().join("node_modules");
        let package = command.parent().unwrap().parent().unwrap();
        assert_eq!(
            options.launch_args,
            [
                "--tsProbeLocations".as_ref(),
                modules.as_os_str(),
                "--ngProbeLocations".as_ref(),
                modules.as_os_str()
            ]
        );
        let options = with_discovered_launch_options(kind, &discovery, options);
        let mut locations = modules.into_os_string();
        locations.push(",");
        locations.push(package);
        assert_eq!(
            options.launch_args,
            [
                "--tsProbeLocations".as_ref(),
                locations.as_os_str(),
                "--ngProbeLocations".as_ref(),
                locations.as_os_str()
            ]
        );
    }

    #[test]
    fn vue_init_options_carry_the_tsdk() {
        let root = tempfile::tempdir().unwrap();
        let path = tempfile::tempdir().unwrap();
        let kind = ServerKind::Vue;
        executable(&path.path().join("node"));
        path_install(path.path(), "vue-language-server", VUE_SERVER);
        assert_eq!(
            web::discover(kind, root.path(), true, path.path().as_os_str()),
            Discovery::NotFound(
                "Vue language server needs TypeScript in the project. Run `npm i -D typescript`"
                    .into()
            )
        );
        let fallback = tsdk(path.path()).canonicalize().unwrap();
        let discovery = web::discover(kind, root.path(), true, path.path().as_os_str());
        let options = web::options(kind, root.path().into(), "file:///test".into(), true);
        let options = with_discovered_launch_options(kind, &discovery, options);
        assert_eq!(
            options.initialization_options,
            Some(json!({"typescript":{"tsdk":fallback}}))
        );

        let local = tsdk(root.path());
        let options = web::options(kind, root.path().into(), "file:///test".into(), true);
        assert_eq!(
            options.initialization_options,
            Some(json!({"typescript":{"tsdk":local}}))
        );
    }

    #[test]
    fn vue_typescript_plugin_resolves_project_then_server_package() {
        let root = tempfile::tempdir().unwrap();
        let server = root.path().join("node_modules").join(VUE_SERVER);
        let command = executable(&server.join("bin/server.js"));
        fs::create_dir_all(root.path().join("node_modules/.bin")).unwrap();
        symlink(
            &command,
            root.path().join("node_modules/.bin/vue-language-server"),
        )
        .unwrap();
        let project = package(root.path(), VUE_PLUGIN, "3.0.0");
        let nested = package(&server, VUE_PLUGIN, "3.0.1");
        assert_eq!(
            vue_typescript_plugin(root.path(), &command),
            Some(json!({"name":VUE_PLUGIN,"location":project,"languages":["vue"]}))
        );
        fs::remove_dir_all(project).unwrap();
        assert_eq!(
            vue_typescript_plugin(root.path(), &command).unwrap()["location"],
            json!(nested)
        );
    }

    #[test]
    fn a_path_server_prefers_its_own_plugin() {
        let root = tempfile::tempdir().unwrap();
        let path = tempfile::tempdir().unwrap();
        let command = path_install(path.path(), "vue-language-server", VUE_SERVER);
        package(root.path(), VUE_PLUGIN, "3.0.0");
        package(path.path(), VUE_SERVER, "3.1.0");
        let sibling = package(path.path(), VUE_PLUGIN, "3.1.0");
        assert_eq!(
            vue_typescript_plugin(root.path(), &command).unwrap()["location"],
            json!(sibling)
        );
        assert_eq!(vue_plugin_version_mismatch(root.path(), &command), None);
        fs::remove_dir_all(sibling).unwrap();
        assert_eq!(
            vue_plugin_version_mismatch(root.path(), &command),
            Some(("3.1.0".into(), "3.0.0".into()))
        );
    }

    #[test]
    fn vue_typescript_plugin_is_refused_outside_the_root_or_server_package() {
        let root = tempfile::tempdir().unwrap();
        let path = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        let command = path_install(path.path(), "vue-language-server", VUE_SERVER);
        let external_plugin = package(external.path(), VUE_PLUGIN, "3.0.0");
        for base in [root.path(), path.path()] {
            fs::create_dir_all(base.join("node_modules/@vue")).unwrap();
            symlink(&external_plugin, base.join("node_modules").join(VUE_PLUGIN)).unwrap();
        }
        assert_eq!(vue_typescript_plugin(root.path(), &command), None);
    }
}
