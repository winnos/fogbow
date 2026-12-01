#![cfg(unix)]

mod support;

use std::{ffi::OsStr, fs, os::unix::fs::PermissionsExt, path::Path};

use support::{project, real_tool_project, stub_tool};
use tempest_format::{Tool, Unavailable, discover};

fn manifest(path: &Path, text: &str) {
    fs::create_dir_all(path).unwrap();
    fs::write(path.join("package.json"), text).unwrap();
}

const PRETTIER: &str = r#"{"devDependencies":{"prettier":"3.9.10"}}"#;

fn node_on_path(root: &Path) -> std::path::PathBuf {
    stub_tool(root, "node", "exit 0")
        .parent()
        .unwrap()
        .to_path_buf()
}

#[test]
fn untrusted_folder_resolves_nothing() {
    let temp = project();
    let root = temp.path();
    let node = node_on_path(root);
    manifest(root, PRETTIER);
    stub_tool(root, "prettier", "exit 0");
    assert_eq!(
        discover(
            Tool::Prettier,
            root,
            &root.join("file.js"),
            false,
            Some(node.as_os_str())
        )
        .unwrap_err(),
        Unavailable::Untrusted
    );
}

#[test]
fn nearest_package_owns_the_file_and_sets_cwd() {
    let temp = project();
    let root = temp.path();
    let node = node_on_path(root);
    let package = root.join("packages/app");
    manifest(root, "{}");
    manifest(&package, r#"{"dependencies":{"prettier":"3.9.10"}}"#);
    stub_tool(root, "prettier", "exit 0");
    stub_tool(&package, "prettier", "exit 0");
    let tool = discover(
        Tool::Prettier,
        root,
        &package.join("src/file.js"),
        true,
        Some(node.as_os_str()),
    )
    .unwrap();
    assert_eq!(tool.cwd, package.canonicalize().unwrap());
}

#[test]
fn hoisted_bin_at_the_root_is_found_from_a_nested_package() {
    let temp = project();
    let root = temp.path();
    let node = node_on_path(root);
    let package = root.join("packages/app");
    manifest(&package, PRETTIER);
    let bin = stub_tool(root, "prettier", "exit 0");
    let tool = discover(
        Tool::Prettier,
        root,
        &package.join("file.js"),
        true,
        Some(node.as_os_str()),
    )
    .unwrap();
    assert_eq!(tool.cwd, package.canonicalize().unwrap());
    assert_eq!(tool.bin, bin);
}

#[test]
fn nested_bin_wins_over_the_hoisted_one() {
    let temp = project();
    let root = temp.path();
    let node = node_on_path(root);
    let package = root.join("packages/app");
    manifest(root, PRETTIER);
    manifest(&package, "{}");
    stub_tool(root, "prettier", "exit 0");
    let bin = stub_tool(&package, "prettier", "exit 0");
    let tool = discover(
        Tool::Prettier,
        root,
        &package.join("file.js"),
        true,
        Some(node.as_os_str()),
    )
    .unwrap();
    assert_eq!(tool.bin, bin);
}

#[test]
fn lookup_never_leaves_the_project_root() {
    let temp = project();
    let root = temp.path().join("root");
    let node = node_on_path(temp.path());
    manifest(&root, PRETTIER);
    stub_tool(temp.path(), "prettier", "exit 0");
    assert_eq!(
        discover(
            Tool::Prettier,
            &root,
            &root.join("file.js"),
            true,
            Some(node.as_os_str())
        )
        .unwrap_err(),
        Unavailable::ToolMissing(Tool::Prettier)
    );
}

#[test]
fn non_executable_bin_is_not_a_tool() {
    let temp = project();
    let root = temp.path();
    let node = node_on_path(root);
    manifest(root, PRETTIER);
    let bin = stub_tool(root, "prettier", "exit 0");
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        discover(
            Tool::Prettier,
            root,
            &root.join("file.js"),
            true,
            Some(node.as_os_str())
        )
        .unwrap_err(),
        Unavailable::ToolMissing(Tool::Prettier)
    );
}

#[test]
fn missing_node_on_path_is_reported() {
    let temp = project();
    let root = temp.path();
    manifest(root, PRETTIER);
    stub_tool(root, "prettier", "exit 0");
    assert_eq!(
        discover(
            Tool::Prettier,
            root,
            &root.join("file.js"),
            true,
            Some(OsStr::new(""))
        )
        .unwrap_err(),
        Unavailable::NodeMissing
    );
}

#[test]
fn file_outside_the_root_is_refused() {
    let temp = project();
    let root = temp.path().join("root");
    manifest(&root, PRETTIER);
    assert_eq!(
        discover(
            Tool::Prettier,
            &root,
            &temp.path().join("other/file.js"),
            true,
            None
        )
        .unwrap_err(),
        Unavailable::OutsideProject
    );
}

#[test]
fn folder_without_package_json_uses_the_root() {
    let temp = project();
    let root = temp.path();
    let node = node_on_path(root);
    manifest(root, PRETTIER);
    stub_tool(root, "prettier", "exit 0");
    let source = root.join("src");
    fs::create_dir(&source).unwrap();
    let tool = discover(
        Tool::Prettier,
        root,
        &source.join("file.js"),
        true,
        Some(node.as_os_str()),
    )
    .unwrap();
    assert_eq!(tool.cwd, root.canonicalize().unwrap());
}

#[test]
fn an_undeclared_tool_is_unavailable_even_with_a_bin() {
    let temp = project();
    let root = temp.path();
    let node = node_on_path(root);
    stub_tool(root, "prettier", "exit 0");
    for manifest_contents in [
        None,
        Some(r#"{"devDependencies":{"some-package":"1.2.3"}}"#),
    ] {
        if let Some(text) = manifest_contents {
            manifest(root, text);
        }
        assert_eq!(
            discover(
                Tool::Prettier,
                root,
                &root.join("file.js"),
                true,
                Some(node.as_os_str())
            )
            .unwrap_err(),
            Unavailable::NotDeclared
        );
    }
}

#[test]
fn pinned_fixture_tools_are_discovered() {
    let project = real_tool_project();
    let root = project.path();
    for (name, tool) in [("prettier", Tool::Prettier), ("eslint", Tool::Eslint)] {
        let resolved = discover(tool, root, &root.join("file.js"), true, None).unwrap();
        assert_eq!(resolved.cwd, root.canonicalize().unwrap());
        assert_eq!(
            resolved.bin,
            root.join("node_modules/.bin")
                .join(name)
                .canonicalize()
                .unwrap()
        );
    }
}

#[test]
fn file_reached_through_a_symlinked_directory_outside_the_root_is_refused() {
    let temp = project();
    let root = temp.path().join("root");
    let outside = temp.path().join("outside");
    let node = node_on_path(&root);
    manifest(&root, PRETTIER);
    stub_tool(&root, "prettier", "exit 0");
    fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("linked")).unwrap();
    assert_eq!(
        discover(
            Tool::Prettier,
            &root,
            &root.join("linked/file.js"),
            true,
            Some(node.as_os_str())
        )
        .unwrap_err(),
        Unavailable::OutsideProject
    );
}

#[test]
fn declaration_above_the_project_root_does_not_count() {
    let temp = project();
    let root = temp.path().join("root");
    let node = node_on_path(&root);
    manifest(temp.path(), PRETTIER);
    manifest(&root, "{}");
    stub_tool(&root, "prettier", "exit 0");
    assert_eq!(
        discover(
            Tool::Prettier,
            &root,
            &root.join("file.js"),
            true,
            Some(node.as_os_str())
        )
        .unwrap_err(),
        Unavailable::NotDeclared
    );
}

#[test]
fn declared_and_installed_tsx_is_discovered() {
    let temp = project();
    let root = temp.path();
    let node = node_on_path(root);
    manifest(root, r#"{"devDependencies":{"tsx":"4.20.0"}}"#);
    let bin = stub_tool(root, "tsx", "exit 0");
    let resolved = discover(
        Tool::Tsx,
        root,
        Path::new("src/main.ts"),
        true,
        Some(node.as_os_str()),
    )
    .unwrap();
    assert_eq!(resolved.bin, bin);
    assert_eq!(resolved.cwd, root.canonicalize().unwrap());
}

#[test]
fn undeclared_tsx_is_unavailable_even_with_a_bin() {
    let temp = project();
    let root = temp.path();
    let node = node_on_path(root);
    manifest(root, "{}");
    stub_tool(root, "tsx", "exit 0");
    assert_eq!(
        discover(
            Tool::Tsx,
            root,
            Path::new("src/main.ts"),
            true,
            Some(node.as_os_str())
        )
        .unwrap_err(),
        Unavailable::NotDeclared
    );
}

#[test]
fn hoisted_ts_node_is_discovered_from_its_nested_package() {
    let temp = project();
    let root = temp.path();
    let node = node_on_path(root);
    let package = root.join("packages/app");
    manifest(&package, r#"{"dependencies":{"ts-node":"10.9.2"}}"#);
    let bin = stub_tool(root, "ts-node", "exit 0");
    let resolved = discover(
        Tool::TsNode,
        root,
        &package.join("src/main.ts"),
        true,
        Some(node.as_os_str()),
    )
    .unwrap();
    assert_eq!(resolved.bin, bin);
    assert_eq!(resolved.cwd, package.canonicalize().unwrap());
}
