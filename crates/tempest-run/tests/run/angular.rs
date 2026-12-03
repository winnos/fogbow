use std::{fs, path::Path};

use tempest_run::{discover_angular_targets, discover_scripts};

const SAMPLE: &str = include_str!("../../../../fixtures/angular-sample/angular.json");

fn write(root: &Path, contents: &str) {
    fs::write(root.join("angular.json"), contents).unwrap();
}

#[test]
fn reads_architect_targets_in_document_order() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), SAMPLE);
    let targets = discover_angular_targets(root.path(), &[]);
    assert_eq!(
        targets
            .iter()
            .map(|row| (row.project.as_str(), row.target.as_str()))
            .collect::<Vec<_>>(),
        [
            ("app", "build"),
            ("app", "serve"),
            ("app", "test"),
            ("ui-lib", "build")
        ]
    );
}

#[test]
fn reads_the_targets_spelling() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        r#"{"projects":{"ui":{"targets":{"test":{}}}}}"#,
    );
    let targets = discover_angular_targets(root.path(), &[]);
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].configuration().unwrap().name, "ng: ui:test");
}

#[test]
fn a_workspace_package_with_its_own_angular_json_is_found() {
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("apps/ui");
    fs::create_dir_all(&workspace).unwrap();
    fs::write(
        root.path().join("package.json"),
        r#"{"workspaces":["apps/*"]}"#,
    )
    .unwrap();
    fs::write(workspace.join("package.json"), r#"{"name":"ui"}"#).unwrap();
    write(&workspace, SAMPLE);
    let targets = discover_angular_targets(root.path(), &discover_scripts(root.path()));
    assert_eq!(targets.len(), 4);
    assert!(
        targets
            .iter()
            .all(|target| target.directory == workspace.canonicalize().unwrap())
    );
}

#[test]
fn comments_and_trailing_commas_are_accepted() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        r#"{
        // Angular workspace
        "projects":{"ui":{"architect":{"serve":{},},},},
    }"#,
    );
    let targets = discover_angular_targets(root.path(), &[]);
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].target, "serve");
}

#[test]
fn an_oversized_or_outside_root_file_is_ignored() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("angular.json");
    fs::File::create(&path)
        .unwrap()
        .set_len(1024 * 1024 + 1)
        .unwrap();
    assert!(discover_angular_targets(root.path(), &[]).is_empty());
    fs::remove_file(path).unwrap();

    #[cfg(unix)]
    {
        let other = tempfile::tempdir().unwrap();
        write(other.path(), SAMPLE);
        std::os::unix::fs::symlink(
            other.path().join("angular.json"),
            root.path().join("angular.json"),
        )
        .unwrap();
        assert!(discover_angular_targets(root.path(), &[]).is_empty());
    }
}

#[test]
fn odd_names_are_skipped() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        r#"{"projects":{
        "bad name":{"architect":{"build":{}}},
        "":{"architect":{"build":{}}},
        "@scope/ui-kit.2":{"targets":{"bad;name":{},"":{},"serve_dev":{}}}
    }}"#,
    );
    let targets = discover_angular_targets(root.path(), &[]);
    assert_eq!(targets.len(), 1);
    assert_eq!(
        (&*targets[0].project, &*targets[0].target),
        ("@scope/ui-kit.2", "serve_dev")
    );
}

#[test]
fn no_file_means_no_targets() {
    let root = tempfile::tempdir().unwrap();
    assert!(discover_angular_targets(root.path(), &[]).is_empty());
}
