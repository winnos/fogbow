use super::*;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};

struct Fixture {
    _temp: tempfile::TempDir,
    project: PathBuf,
    bin: PathBuf,
    package: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::Builder::new()
            .prefix("Dự án thử ")
            .tempdir()
            .unwrap();
        let project = temp.path().join("project");
        let bin = temp.path().join("system/bin");
        let package = temp
            .path()
            .join("system/node_modules/typescript-language-server");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(&bin).unwrap();
        Self {
            _temp: temp,
            project,
            bin,
            package,
        }
    }
    fn executable(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "#!/usr/bin/env node\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fn node(&self) {
        Self::executable(&self.bin.join("node"));
    }
    fn project_server(&self) -> PathBuf {
        let command = self
            .project
            .join("node_modules/.bin/typescript-language-server");
        Self::executable(&command);
        command.canonicalize().unwrap()
    }
    fn path_server(&self) -> PathBuf {
        let command = self.package.join("lib/cli.mjs");
        Self::executable(&command);
        fs::write(
            self.package.join("package.json"),
            r#"{"name":"typescript-language-server"}"#,
        )
        .unwrap();
        symlink(&command, self.bin.join("typescript-language-server")).unwrap();
        command.canonicalize().unwrap()
    }
    fn typescript(&self, own_dependency: bool) -> PathBuf {
        let path = if own_dependency {
            self.package.join("node_modules/typescript/lib/tsserver.js")
        } else {
            self.package
                .parent()
                .unwrap()
                .join("typescript/lib/tsserver.js")
        };
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "// TypeScript server entrypoint\n").unwrap();
        path.canonicalize().unwrap()
    }
    fn discover(&self, trusted: bool) -> Discovery {
        self.discover_with(trusted, None)
    }
    fn discover_with(&self, trusted: bool, tsdk: Option<&Path>) -> Discovery {
        discover(&self.project, trusted, self.bin.as_os_str(), tsdk)
    }
    fn project_typescript(&self) -> PathBuf {
        let lib = self.project.join("node_modules/typescript/lib");
        fs::create_dir_all(&lib).unwrap();
        fs::write(lib.join("tsserver.js"), "").unwrap();
        lib
    }
}
fn found(discovery: Discovery) -> Found {
    match discovery {
        Discovery::Found(found) => found,
        other => panic!("{other:?}"),
    }
}

#[test]
fn empty_tsdk_is_todays_discovery() {
    let fixture = Fixture::new();
    fixture.node();
    fixture.project_server();
    fixture.path_server();
    fixture.typescript(false);
    for trusted in [false, true] {
        assert_eq!(
            fixture.discover_with(trusted, Some(Path::new(""))),
            fixture.discover(trusted)
        );
    }
}

#[test]
fn trusted_tsdk_sets_tsserver_path_and_keeps_the_normal_launcher() {
    let fixture = Fixture::new();
    fixture.node();
    let command = fixture.project_server();
    let tsserver = fixture.typescript(false);
    assert_eq!(
        found(fixture.discover_with(true, tsserver.parent())),
        Found {
            command,
            tsserver_path: Some(tsserver),
            forced_tsserver_path: None,
        }
    );
}

#[test]
fn a_relative_tsdk_resolves_against_the_project_root() {
    let fixture = Fixture::new();
    fixture.node();
    fixture.project_server();
    let lib = fixture.project_typescript();
    let relative = lib.strip_prefix(&fixture.project).unwrap();
    let result = found(fixture.discover_with(true, Some(relative)));
    assert_eq!(
        result.tsserver_path,
        Some(lib.join("tsserver.js").canonicalize().unwrap())
    );
}

#[test]
fn a_relative_tsdk_cannot_resolve_outside_the_trusted_root() {
    let fixture = Fixture::new();
    fixture.node();
    fixture.project_server();
    fs::create_dir(fixture.project.join("sdk")).unwrap();
    let external = fixture.typescript(false);
    symlink(external, fixture.project.join("sdk/tsserver.js")).unwrap();
    assert!(matches!(
        fixture.discover_with(true, Some(Path::new("sdk"))),
        Discovery::NotFound(reason) if reason.contains("resolves outside the project folder")
    ));
}

#[test]
fn untrusted_project_local_tsdk_is_ignored() {
    let fixture = Fixture::new();
    fixture.node();
    fixture.path_server();
    fixture.typescript(false);
    let lib = fixture.project_typescript();
    for tsdk in [
        lib.as_path(),
        Path::new("node_modules/typescript/lib"),
        Path::new("missing"),
    ] {
        assert_eq!(
            fixture.discover_with(false, Some(tsdk)),
            fixture.discover(false)
        );
    }
}

#[test]
fn an_untrusted_tsdk_whose_tsserver_links_into_the_root_is_ignored() {
    let fixture = Fixture::new();
    fixture.node();
    fixture.path_server();
    fixture.typescript(false);
    let alias = fixture._temp.path().join("external-sdk");
    fs::create_dir(&alias).unwrap();
    symlink(
        fixture.project_typescript().join("tsserver.js"),
        alias.join("tsserver.js"),
    )
    .unwrap();
    assert_eq!(
        fixture.discover_with(false, Some(&alias)),
        fixture.discover(false)
    );
}

#[test]
fn untrusted_external_tsdk_becomes_the_forced_path() {
    let fixture = Fixture::new();
    fixture.node();
    let command = fixture.path_server();
    let adjacent = fixture.typescript(false);
    let external = fixture._temp.path().join("external/lib");
    fs::create_dir_all(&external).unwrap();
    let tsserver = external.join("tsserver.js");
    fs::write(&tsserver, "").unwrap();
    assert_eq!(
        found(fixture.discover(false)).forced_tsserver_path,
        Some(adjacent)
    );
    assert_eq!(
        found(fixture.discover_with(false, Some(&external))),
        Found {
            command,
            tsserver_path: None,
            forced_tsserver_path: Some(tsserver.canonicalize().unwrap()),
        }
    );
}

#[test]
fn missing_relative_tsdk_uses_automatic_discovery() {
    let fixture = Fixture::new();
    fixture.node();
    let launcher = fixture.project_server();
    let result = found(fixture.discover_with(true, Some(Path::new("missing"))));
    assert_eq!(result.command, launcher);
    assert_eq!(result.tsserver_path, None);
    let (_, warning) = discover_with_tsdk_warning(
        &fixture.project,
        true,
        fixture.bin.as_os_str(),
        Some(Path::new("missing")),
    );
    assert!(warning.unwrap().contains("Using Automatic"));
}

#[test]
fn an_absolute_tsdk_without_tsserver_js_is_not_found_with_its_path() {
    let fixture = Fixture::new();
    fixture.node();
    fixture.project_server();
    let missing = fixture.project.canonicalize().unwrap().join("missing");
    assert_eq!(
        fixture.discover_with(true, Some(&missing)),
        Discovery::NotFound(format!(
            "typescript.tsdk has no tsserver.js: {}",
            missing.join("tsserver.js").display()
        ))
    );
}
#[test]
fn trusted_prefers_project_bin() {
    let fixture = Fixture::new();
    fixture.node();
    let project = fixture.project_server();
    fixture.path_server();
    assert_eq!(
        found(fixture.discover(true)),
        Found {
            command: project,
            tsserver_path: None,
            forced_tsserver_path: None
        }
    );
}
#[test]
fn untrusted_never_returns_project_bin() {
    let fixture = Fixture::new();
    fixture.node();
    fixture.project_server();
    assert!(matches!(fixture.discover(false), Discovery::NotFound(_)));
    let system = fixture.path_server();
    let typescript = fixture.typescript(false);
    assert_eq!(
        found(fixture.discover(false)),
        Found {
            command: system,
            tsserver_path: None,
            forced_tsserver_path: Some(typescript)
        }
    );
}
#[test]
fn falls_back_to_path() {
    let fixture = Fixture::new();
    fixture.node();
    let system = fixture.path_server();
    assert_eq!(
        found(fixture.discover(true)),
        Found {
            command: system,
            tsserver_path: None,
            forced_tsserver_path: None
        }
    );
}
#[test]
fn missing_node_is_not_found() {
    let fixture = Fixture::new();
    fixture.project_server();
    fixture.path_server();
    fixture.typescript(false);
    for trusted in [false, true] {
        assert!(
            matches!(fixture.discover(trusted), Discovery::NotFound(reason) if reason.contains("Node.js"))
        );
    }
}
#[test]
fn nothing_installed_is_not_found() {
    let fixture = Fixture::new();
    fixture.node();
    for trusted in [false, true] {
        assert!(matches!(fixture.discover(trusted), Discovery::NotFound(_)));
    }
}
#[test]
fn untrusted_result_carries_typescript_adjacent_to_path_server() {
    for own_dependency in [false, true] {
        let fixture = Fixture::new();
        fixture.node();
        let command = fixture.path_server();
        let typescript = fixture.typescript(own_dependency);
        assert_eq!(
            found(fixture.discover(false)),
            Found {
                command,
                tsserver_path: None,
                forced_tsserver_path: Some(typescript)
            }
        );
    }
}
#[test]
fn untrusted_rejects_path_server_located_inside_project() {
    let fixture = Fixture::new();
    fixture.node();
    let project = fixture.project_server();
    symlink(project, fixture.bin.join("typescript-language-server")).unwrap();
    // Even an adjacent dependency outside the project must not rescue its server.
    fs::create_dir_all(
        fixture
            .project
            .join("node_modules/.bin/node_modules/typescript/lib"),
    )
    .unwrap();
    symlink(
        fixture.typescript(false),
        fixture
            .project
            .join("node_modules/.bin/node_modules/typescript/lib/tsserver.js"),
    )
    .unwrap();
    assert!(
        matches!(fixture.discover(false), Discovery::NotFound(reason) if reason.contains("inside"))
    );
}
#[test]
fn untrusted_without_adjacent_typescript_is_not_found() {
    let fixture = Fixture::new();
    fixture.node();
    fixture.path_server();
    assert!(
        matches!(fixture.discover(false), Discovery::NotFound(reason) if reason.contains("own"))
    );
    let project_typescript = fixture
        .project
        .join("node_modules/typescript/lib/tsserver.js");
    fs::create_dir_all(project_typescript.parent().unwrap()).unwrap();
    fs::write(&project_typescript, "").unwrap();
    let adjacent = fixture.package.parent().unwrap().join("typescript/lib");
    fs::create_dir_all(&adjacent).unwrap();
    symlink(project_typescript, adjacent.join("tsserver.js")).unwrap();
    assert!(
        matches!(fixture.discover(false), Discovery::NotFound(_)),
        "symlink into project must not be forced"
    );
}
#[test]
fn untrusted_skips_project_aliases_and_finds_an_external_path_server() {
    let fixture = Fixture::new();
    fixture.node();
    fixture.path_server();
    let typescript = fixture.typescript(false);
    let project_bin = fixture.project.join("node_modules/.bin");
    fixture.project_server();
    let path = std::env::join_paths([&project_bin, &fixture.bin]).unwrap();
    let root_alias = fixture.project.with_file_name("project-alias");
    symlink(&fixture.project, &root_alias).unwrap();
    let result = found(discover(&root_alias, false, &path, None));
    assert!(
        !result
            .command
            .starts_with(fixture.project.canonicalize().unwrap())
    );
    assert_eq!(result.forced_tsserver_path, Some(typescript));
}
#[test]
fn non_executable_path_entries_are_not_servers() {
    let fixture = Fixture::new();
    fixture.node();
    fixture.path_server();
    fixture.typescript(false);
    fs::set_permissions(
        fixture.package.join("lib/cli.mjs"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert!(matches!(fixture.discover(false), Discovery::NotFound(_)));
}

#[test]
fn untrusted_empty_path_cannot_search_the_launch_directory() {
    if let Some(root) = std::env::var_os("TEMPEST_EMPTY_PATH_ROOT") {
        assert!(external_node(Path::new(&root), OsStr::new("")).is_none());
        return;
    }
    let fixture = Fixture::new();
    fixture.node();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "discovery::tests::untrusted_empty_path_cannot_search_the_launch_directory",
            "--nocapture",
        ])
        .current_dir(&fixture.bin)
        .env("TEMPEST_EMPTY_PATH_ROOT", &fixture.project)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn a_relative_tsdk_with_parent_components_cannot_leave_the_trusted_root() {
    let fixture = Fixture::new();
    fixture.node();
    fixture.project_server();
    let external = fixture._temp.path().join("external/lib");
    fs::create_dir_all(&external).unwrap();
    fs::write(external.join("tsserver.js"), "").unwrap();
    assert!(matches!(
        fixture.discover_with(true, Some(Path::new("../external/lib"))),
        Discovery::NotFound(reason) if reason.contains("resolves outside the project folder")
    ));
    // The same folder named by an absolute path is an explicit external choice.
    assert_eq!(
        found(fixture.discover_with(true, Some(&external))).tsserver_path,
        Some(external.join("tsserver.js").canonicalize().unwrap())
    );
}

#[test]
fn an_untrusted_absolute_tsdk_through_an_alias_of_the_root_is_ignored() {
    let fixture = Fixture::new();
    fixture.node();
    fixture.path_server();
    fixture.typescript(false);
    fixture.project_typescript();
    let alias = fixture._temp.path().join("project-alias");
    symlink(&fixture.project, &alias).unwrap();
    assert_eq!(
        fixture.discover_with(false, Some(&alias.join("node_modules/typescript/lib"))),
        fixture.discover(false)
    );
}
