use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use tempest_test::{ConfigCache, DetectError, RunnerKind, detect, detect_all, runner_for_file};

fn manifest(dir: &Path, contents: &str) {
    fs::write(dir.join("package.json"), contents).unwrap();
}

fn binary(dir: &Path, name: &str, mode: u32) -> PathBuf {
    let bin = dir.join("node_modules/.bin");
    fs::create_dir_all(&bin).unwrap();
    let path = bin.join(name);
    fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    path
}

#[test]
fn detects_jest_from_dev_dependencies() {
    let project = tempfile::tempdir().unwrap();
    manifest(project.path(), r#"{"devDependencies":{"jest":"30"}}"#);
    assert_eq!(
        detect(project.path(), project.path())
            .unwrap()
            .unwrap()
            .kind,
        RunnerKind::Jest
    );
}

#[test]
fn detects_vitest_from_dependencies() {
    let project = tempfile::tempdir().unwrap();
    manifest(project.path(), r#"{"dependencies":{"vitest":"5"}}"#);
    assert_eq!(
        detect(project.path(), project.path())
            .unwrap()
            .unwrap()
            .kind,
        RunnerKind::Vitest
    );
}

#[test]
fn detects_mocha_and_prefers_jest_when_both_are_declared() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    manifest(root, r#"{"devDependencies":{"mocha":"12"}}"#);
    assert_eq!(detect(root, root).unwrap().unwrap().kind, RunnerKind::Mocha);
    manifest(root, r#"{"devDependencies":{"mocha":"12","jest":"30"}}"#);
    assert_eq!(detect(root, root).unwrap().unwrap().kind, RunnerKind::Jest);
}

#[test]
fn karma_takes_precedence_over_mocha_in_a_karma_mocha_package() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    manifest(root, r#"{"devDependencies":{"karma":"6.4.4"}}"#);
    assert_eq!(detect(root, root).unwrap().unwrap().kind, RunnerKind::Karma);
    manifest(
        root,
        r#"{"devDependencies":{"karma":"6.4.4","karma-mocha":"2.0.1","mocha":"12.0.3"}}"#,
    );
    assert_eq!(detect(root, root).unwrap().unwrap().kind, RunnerKind::Karma);
    let all = detect_all(root, root).unwrap();
    assert_eq!(
        all.iter().map(|runner| runner.kind).collect::<Vec<_>>(),
        [RunnerKind::Karma, RunnerKind::Mocha]
    );

    manifest(
        root,
        r#"{"devDependencies":{"vitest":"5","jest":"30","karma":"6","mocha":"12","@playwright/test":"1"}}"#,
    );
    assert_eq!(
        detect_all(root, root)
            .unwrap()
            .iter()
            .map(|runner| runner.kind)
            .collect::<Vec<_>>(),
        [
            RunnerKind::Vitest,
            RunnerKind::Jest,
            RunnerKind::Karma,
            RunnerKind::Mocha,
            RunnerKind::Playwright
        ],
    );
}

#[test]
fn playwright_uses_the_scoped_package_name_and_follows_vitest() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    manifest(root, r#"{"devDependencies":{"@playwright/test":"1.65.0"}}"#);
    assert_eq!(
        detect(root, root).unwrap().unwrap().kind,
        RunnerKind::Playwright
    );
    manifest(
        root,
        r#"{"devDependencies":{"@playwright/test":"1.65.0","vitest":"5"}}"#,
    );
    assert_eq!(
        detect(root, root).unwrap().unwrap().kind,
        RunnerKind::Vitest
    );
    let all = detect_all(root, root).unwrap();
    assert_eq!(
        all.iter().map(|runner| runner.kind).collect::<Vec<_>>(),
        [RunnerKind::Vitest, RunnerKind::Playwright]
    );
}

#[test]
fn cypress_is_detected_and_follows_playwright_in_the_same_manifest() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    manifest(root, r#"{"devDependencies":{"cypress":"14"}}"#);
    let cypress = detect(root, root).unwrap().unwrap();
    assert_eq!(cypress.kind, RunnerKind::Cypress);
    assert_eq!(cypress.kind.name(), "cypress");
    assert_eq!(cypress.kind.package(), "cypress");

    manifest(
        root,
        r#"{"devDependencies":{"cypress":"14","@playwright/test":"1"}}"#,
    );
    assert_eq!(
        detect(root, root).unwrap().unwrap().kind,
        RunnerKind::Playwright
    );
    assert_eq!(
        detect_all(root, root)
            .unwrap()
            .iter()
            .map(|runner| runner.kind)
            .collect::<Vec<_>>(),
        [RunnerKind::Playwright, RunnerKind::Cypress]
    );
}

#[test]
fn prefers_vitest_when_one_manifest_declares_both() {
    let project = tempfile::tempdir().unwrap();
    manifest(
        project.path(),
        r#"{"dependencies":{"jest":"30"},"devDependencies":{"vitest":"5"}}"#,
    );
    binary(project.path(), "jest", 0o755);
    assert_eq!(
        detect(project.path(), project.path())
            .unwrap()
            .unwrap()
            .kind,
        RunnerKind::Vitest
    );
    let runners = detect_all(project.path(), project.path()).unwrap();
    assert_eq!(
        runners.iter().map(|runner| runner.kind).collect::<Vec<_>>(),
        [RunnerKind::Vitest, RunnerKind::Jest]
    );
    assert!(runners[0].bin.is_none());
    assert!(runners[1].bin.is_some());
}

#[test]
fn the_nearest_declaring_manifest_wins_in_a_workspace() {
    let project = tempfile::tempdir().unwrap();
    let package = project.path().join("packages/app");
    fs::create_dir_all(&package).unwrap();
    manifest(project.path(), r#"{"dependencies":{"vitest":"5"}}"#);
    manifest(&package, r#"{"devDependencies":{"jest":"30"}}"#);
    let runner = detect(project.path(), &package).unwrap().unwrap();
    assert_eq!(runner.kind, RunnerKind::Jest);
    assert_eq!(runner.package_dir, package.canonicalize().unwrap());
}

#[test]
fn finds_a_hoisted_binary_in_an_ancestor() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path().canonicalize().unwrap();
    let package = root.join("packages/app");
    fs::create_dir_all(&package).unwrap();
    manifest(&package, r#"{"devDependencies":{"jest":"30"}}"#);
    let target = binary(&root, "jest-entry", 0o755);
    let shim = target.with_file_name("jest");
    std::os::unix::fs::symlink("jest-entry", &shim).unwrap();
    assert_eq!(detect(&root, &package).unwrap().unwrap().bin, Some(shim));
}

#[test]
fn a_declared_runner_without_a_binary_has_no_bin() {
    let project = tempfile::tempdir().unwrap();
    manifest(project.path(), r#"{"dependencies":{"jest":"30"}}"#);
    binary(project.path(), "vitest", 0o755);
    assert_eq!(
        detect(project.path(), project.path()).unwrap().unwrap().bin,
        None
    );
}

#[test]
fn falls_back_to_an_installed_binary_when_nothing_is_declared() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path().canonicalize().unwrap();
    manifest(&root, r#"{"dependencies":{"vitest":false}}"#);
    let jest = binary(&root, "jest", 0o755);
    assert_eq!(detect(&root, &root).unwrap().unwrap().bin, Some(jest));
    let vitest = binary(&root, "vitest", 0o755);
    assert_eq!(detect(&root, &root).unwrap().unwrap().bin, Some(vitest));
}

#[test]
fn returns_none_without_a_runner() {
    let project = tempfile::tempdir().unwrap();
    assert_eq!(detect(project.path(), project.path()).unwrap(), None);
}

#[test]
fn ignores_a_non_executable_binary() {
    let project = tempfile::tempdir().unwrap();
    binary(project.path(), "jest", 0o644);
    assert_eq!(detect(project.path(), project.path()).unwrap(), None);
}

#[test]
fn ignores_a_manifest_with_comments() {
    let project = tempfile::tempdir().unwrap();
    manifest(
        project.path(),
        r#"{/* comment */ "dependencies":{"jest":"30"}}"#,
    );
    assert_eq!(detect(project.path(), project.path()).unwrap(), None);
}

#[test]
fn does_not_look_above_the_project_root() {
    let parent = tempfile::tempdir().unwrap();
    let project = parent.path().join("project");
    fs::create_dir(&project).unwrap();
    manifest(parent.path(), r#"{"dependencies":{"jest":"30"}}"#);
    binary(parent.path(), "jest", 0o755);
    assert_eq!(detect(&project, &project).unwrap(), None);
}

#[test]
fn rejects_a_package_directory_outside_the_project() {
    let project = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    assert!(matches!(
        detect(project.path(), outside.path()),
        Err(DetectError::OutsideProject)
    ));
}

fn playwright_package(other: &str) -> tempfile::TempDir {
    let project = tempfile::tempdir().unwrap();
    let dependencies = serde_json::json!({"@playwright/test": "1", other: "1"});
    manifest(
        project.path(),
        &serde_json::json!({"devDependencies": dependencies}).to_string(),
    );
    project
}

fn file_runner(root: &Path, file: &str, source: &str, cache: &ConfigCache) -> RunnerKind {
    runner_for_file(root, root, &root.join(file), source, cache)
        .unwrap()
        .unwrap()
        .kind
}

#[test]
fn a_file_importing_playwright_test_uses_playwright_in_a_vitest_package() {
    let project = playwright_package("vitest");
    let cache = ConfigCache::default();
    for source in [
        "import { test } from '@playwright/test';",
        "const { test } = require('@playwright/test');",
    ] {
        assert_eq!(
            file_runner(project.path(), "auth.spec.ts", source, &cache),
            RunnerKind::Playwright
        );
    }
}

#[test]
fn a_file_under_test_dir_uses_playwright() {
    let project = playwright_package("vitest");
    let root = project.path();
    fs::write(root.join("playwright.config.ts"), "import { defineConfig } from '@playwright/test'; export default defineConfig({ testDir: './e2e' });").unwrap();
    let cache = ConfigCache::default();
    assert_eq!(
        file_runner(root, "e2e/auth.spec.ts", "", &cache),
        RunnerKind::Playwright
    );
    assert_eq!(
        file_runner(root, "e2e-helpers/auth.spec.ts", "", &cache),
        RunnerKind::Vitest
    );
}

#[test]
fn a_unit_test_in_a_mixed_package_keeps_vitest() {
    let project = playwright_package("vitest");
    let source = "// import { test } from '@playwright/test';\nimport { test } from 'vitest';";
    assert_eq!(
        file_runner(
            project.path(),
            "math.test.ts",
            source,
            &ConfigCache::default()
        ),
        RunnerKind::Vitest
    );
}

#[test]
fn a_playwright_only_package_is_unchanged() {
    let project = tempfile::tempdir().unwrap();
    manifest(
        project.path(),
        r#"{"devDependencies":{"@playwright/test":"1"}}"#,
    );
    assert_eq!(
        file_runner(project.path(), "math.test.ts", "", &ConfigCache::default()),
        RunnerKind::Playwright
    );
}

#[test]
fn mocha_keeps_precedence_without_a_playwright_import() {
    let project = playwright_package("mocha");
    let root = project.path();
    fs::write(
        root.join("playwright.config.js"),
        "module.exports = { testDir: process.env.TEST_DIR };",
    )
    .unwrap();
    assert_eq!(
        file_runner(root, "math.test.js", "", &ConfigCache::default()),
        RunnerKind::Mocha
    );
}

#[test]
fn a_changed_config_mtime_refreshes_the_test_dir() {
    let project = playwright_package("vitest");
    let root = project.path();
    let config = root.join("playwright.config.mjs");
    let write = |source, seconds| {
        fs::write(&config, source).unwrap();
        fs::File::open(&config)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
            .unwrap();
    };
    write("export default { testDir: './e2e' };", 100);
    let cache = ConfigCache::default();
    assert_eq!(
        file_runner(root, "e2e/auth.spec.ts", "", &cache),
        RunnerKind::Playwright
    );
    write("export default { testDir: './browser' };", 100);
    assert_eq!(
        file_runner(root, "e2e/auth.spec.ts", "", &cache),
        RunnerKind::Playwright
    );
    fs::File::open(&config)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(200))
        .unwrap();
    assert_eq!(
        file_runner(root, "e2e/auth.spec.ts", "", &cache),
        RunnerKind::Vitest
    );
    assert_eq!(
        file_runner(root, "browser/auth.spec.ts", "", &cache),
        RunnerKind::Playwright
    );
}

#[test]
fn a_nested_mocha_package_keeps_its_runner_in_a_mixed_workspace() {
    let project = playwright_package("jest");
    let root = project.path();
    let package = root.join("packages/nested");
    fs::create_dir_all(&package).unwrap();
    manifest(&package, r#"{"devDependencies":{"mocha":"12"}}"#);

    let file = package.join("math.test.ts");
    let runner = runner_for_file(root, &package, &file, "", &ConfigCache::default()).unwrap();
    assert_eq!(runner, detect(root, &package).unwrap());
    assert_eq!(runner.unwrap().kind, RunnerKind::Mocha);
}

#[test]
fn a_file_under_test_dir_in_an_mts_config_uses_playwright() {
    let project = playwright_package("vitest");
    let root = project.path();
    fs::write(
        root.join("playwright.config.mts"),
        "export default { testDir: './e2e' };",
    )
    .unwrap();

    assert_eq!(
        file_runner(root, "e2e/auth.spec.ts", "", &ConfigCache::default()),
        RunnerKind::Playwright
    );
}

#[test]
fn detects_cargo_in_the_nearest_crate_through_a_linked_project_root() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path().join("project");
    let crate_dir = root.join("member");
    fs::create_dir_all(crate_dir.join("src")).unwrap();
    fs::write(root.join("Cargo.toml"), "[workspace]").unwrap();
    fs::write(crate_dir.join("Cargo.toml"), "[package]").unwrap();
    let tools = project.path().join("tools");
    fs::create_dir(&tools).unwrap();
    let cargo = tools.join("cargo");
    fs::write(&cargo, "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();
    let alias = project.path().join("alias");
    std::os::unix::fs::symlink(&root, &alias).unwrap();

    let file = alias.join("member/src/lib.rs");
    let runner = tempest_test::detect_cargo(&alias, &file, tools.as_os_str())
        .unwrap()
        .unwrap();
    assert_eq!(runner.kind, RunnerKind::Cargo);
    assert_eq!(runner.kind.name(), "cargo");
    assert_eq!(runner.kind.package(), "cargo");
    assert_eq!(runner.package_dir, crate_dir.canonicalize().unwrap());
    assert_eq!(runner.bin, Some(cargo));

    fs::remove_file(crate_dir.join("Cargo.toml")).unwrap();
    let runner = tempest_test::detect_cargo(&alias, &file, tools.as_os_str())
        .unwrap()
        .unwrap();
    assert_eq!(runner.package_dir, root.canonicalize().unwrap());
}

#[test]
fn detects_cargo_without_a_path_binary_and_excludes_javascript_files() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    fs::write(root.join("Cargo.toml"), "[package]").unwrap();
    let path = root.join("uninstalled");
    let runner = tempest_test::detect_cargo(root, &root.join("lib.rs"), path.as_os_str())
        .unwrap()
        .unwrap();
    assert_eq!(runner.kind, RunnerKind::Cargo);
    assert_eq!(runner.bin, None);

    manifest(root, r#"{"devDependencies":{"jest":"30","cargo":"1"}}"#);
    binary(root, "cargo", 0o755);
    let file = root.join("widget.test.ts");
    assert!(
        tempest_test::detect_cargo(root, &file, path.as_os_str())
            .unwrap()
            .is_none()
    );
    let runner = runner_for_file(root, root, &file, "", &ConfigCache::default())
        .unwrap()
        .unwrap();
    assert_eq!(runner.kind, RunnerKind::Jest);
    assert_eq!(detect_all(root, root).unwrap(), [runner]);

    fs::remove_file(root.join("package.json")).unwrap();
    assert!(detect(root, root).unwrap().is_none());
    assert!(detect_all(root, root).unwrap().is_empty());
}

#[test]
fn detects_cargo_only_when_file_and_manifest_are_within_the_project() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("project");
    fs::create_dir(&root).unwrap();
    let outside = parent.path().join("Cargo.toml");
    fs::write(&outside, "[package]").unwrap();
    let file = root.join("src/lib.rs");
    let path = parent.path().join("tools");

    assert!(
        tempest_test::detect_cargo(&root, &file, path.as_os_str())
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        tempest_test::detect_cargo(&root, &parent.path().join("lib.rs"), path.as_os_str()),
        Err(DetectError::OutsideProject)
    ));

    std::os::unix::fs::symlink(&outside, root.join("Cargo.toml")).unwrap();
    assert!(matches!(
        tempest_test::detect_cargo(&root, &file, path.as_os_str()),
        Err(DetectError::OutsideProject)
    ));
}
