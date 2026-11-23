use std::{fs, path::Path};

use tempest_run::{Script, discover_scripts};

fn manifest(dir: &Path, contents: &str) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("package.json"), contents).unwrap();
}

#[test]
fn discovers_scripts_in_manifest_order_and_ignores_non_strings() {
    let root = tempfile::tempdir().unwrap();
    manifest(
        root.path(),
        r#"{
            "name": "root",
            "scripts": {"z": "echo last", "numeric": 3, "a": "echo first"}
        }"#,
    );
    let packages = discover_scripts(root.path());
    assert_eq!(packages.len(), 1);
    assert_eq!(packages[0].dir, root.path().canonicalize().unwrap());
    assert_eq!(packages[0].name.as_deref(), Some("root"));
    assert_eq!(
        packages[0].scripts,
        [
            Script {
                name: "z".into(),
                command: "echo last".into(),
            },
            Script {
                name: "a".into(),
                command: "echo first".into(),
            },
        ],
    );
}

#[test]
fn a_missing_scripts_key_still_yields_a_package() {
    let root = tempfile::tempdir().unwrap();
    manifest(root.path(), "{}");
    let packages = discover_scripts(root.path());
    assert_eq!(packages.len(), 1);
    assert_eq!(packages[0].name, None);
    assert!(packages[0].scripts.is_empty());
}

#[test]
fn rejects_jsonc_extensions_in_package_manifests() {
    let root = tempfile::tempdir().unwrap();
    for source in [
        r#"{"scripts": /* comment */ {"test": "echo ok"}}"#,
        "{\n// comment\n\"scripts\": {\"test\": \"echo ok\"}}",
        r#"{"scripts":{"test":"echo ok",}}"#,
        r#"{"workspaces":["packages/a",]}"#,
    ] {
        manifest(root.path(), source);
        assert!(discover_scripts(root.path()).is_empty(), "{source}");
    }

    manifest(
        root.path(),
        r#"{"scripts":{"test":"echo \"https://example.invalid/,}\""}}"#,
    );
    assert_eq!(
        discover_scripts(root.path())[0].scripts[0].command,
        "echo \"https://example.invalid/,}\""
    );
}

#[test]
fn expands_single_level_workspaces_and_skips_directories_without_manifests() {
    let root = tempfile::tempdir().unwrap();
    manifest(
        root.path(),
        r#"{"name":"root","workspaces":["packages/*"]}"#,
    );
    manifest(&root.path().join("packages/z"), r#"{"name":"z"}"#);
    manifest(&root.path().join("packages/a"), r#"{"name":"a"}"#);
    fs::create_dir(root.path().join("packages/empty")).unwrap();

    let packages = discover_scripts(root.path());
    assert_eq!(
        packages
            .iter()
            .map(|pkg| pkg.name.as_deref().unwrap())
            .collect::<Vec<_>>(),
        ["root", "a", "z"],
    );
}

#[test]
fn accepts_the_object_form_and_literal_members_once() {
    let root = tempfile::tempdir().unwrap();
    manifest(
        root.path(),
        r#"{"workspaces":{"packages":["packages/one","packages/*","."]}}"#,
    );
    manifest(&root.path().join("packages/one"), r#"{"name":"one"}"#);

    let packages = discover_scripts(root.path());
    assert_eq!(packages.len(), 2);
    assert_eq!(packages[1].name.as_deref(), Some("one"));
}

#[cfg(unix)]
#[test]
fn skips_escaping_members_symlinks_and_unsupported_globs() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let outside = temp.path().join("outside");
    manifest(&outside, r#"{"name":"outside"}"#);
    manifest(
        &root,
        r#"{"workspaces":["../outside","escape","escape/*","**","!exclude","packages/?"]}"#,
    );
    manifest(&root.join("packages/a"), r#"{"name":"unsupported"}"#);
    symlink(&outside, root.join("escape")).unwrap();
    let packages = discover_scripts(&root);
    assert_eq!(packages.len(), 1);
    assert_eq!(packages[0].dir, root.canonicalize().unwrap());
}

#[test]
fn skips_missing_invalid_and_oversized_manifests() {
    let root = tempfile::tempdir().unwrap();
    assert!(discover_scripts(root.path()).is_empty());
    manifest(root.path(), "{invalid}");
    assert!(discover_scripts(root.path()).is_empty());

    let mut contents = "{}".to_owned();
    contents.extend(std::iter::repeat_n(' ', 1024 * 1024 - contents.len()));
    manifest(root.path(), &contents);
    assert_eq!(discover_scripts(root.path()).len(), 1);
    contents.push(' ');
    manifest(root.path(), &contents);
    assert!(discover_scripts(root.path()).is_empty());
}
