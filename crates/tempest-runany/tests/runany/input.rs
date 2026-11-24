use std::{fs, path::Path};

use tempest_runany::{Catalog, Input, parse};

fn project(manifest: &str) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("package.json"), manifest).unwrap();
    fs::write(root.path().join("pnpm-lock.yaml"), "").unwrap();
    root
}

fn catalog() -> (tempfile::TempDir, Catalog) {
    let root = project(r#"{"scripts":{"dev":"echo dev","with space":"echo quoted"}}"#);
    let catalog = Catalog::discover(root.path()).unwrap();
    (root, catalog)
}

fn assert_shell(catalog: &Catalog, line: &str) {
    assert_eq!(
        parse(line, catalog),
        Input::Command {
            line: line.trim().into()
        }
    );
}

fn script(root: &Path, name: &str) -> Input {
    Input::Script {
        package_dir: root.canonicalize().unwrap(),
        script: name.into(),
    }
}

#[test]
fn classifies_blank_input_as_empty() {
    let (_root, catalog) = catalog();
    assert_eq!(parse("", &catalog), Input::Empty);
    assert_eq!(parse(" \t\n", &catalog), Input::Empty);
}

#[test]
fn routes_the_detected_manager_form_to_the_script() {
    let (root, catalog) = catalog();
    assert_eq!(parse("pnpm run dev", &catalog), script(root.path(), "dev"));
    assert_eq!(
        parse("pnpm run 'with space'", &catalog),
        script(root.path(), "with space")
    );
}

#[test]
fn sends_another_manager_to_the_shell() {
    let (_root, catalog) = catalog();
    assert_shell(&catalog, "npm run dev");
}

#[test]
fn sends_extra_words_to_the_shell() {
    let (_root, catalog) = catalog();
    assert_shell(&catalog, "  pnpm run dev --watch  ");
}

#[test]
fn sends_an_undeclared_script_to_the_shell() {
    let (_root, catalog) = catalog();
    assert_shell(&catalog, "pnpm run missing");
}

#[test]
fn sends_unbalanced_quotes_to_the_shell() {
    let (_root, catalog) = catalog();
    assert_shell(&catalog, "pnpm run 'dev");
}

#[test]
fn sends_manager_shorthand_to_the_shell() {
    let (_root, catalog) = catalog();
    assert_shell(&catalog, "pnpm dev");
}

#[test]
fn matches_only_root_package_scripts() {
    let root = project(r#"{"scripts":{"dev":"echo root"},"workspaces":["member"]}"#);
    let member = root.path().join("member");
    fs::create_dir(&member).unwrap();
    fs::write(
        member.join("package.json"),
        r#"{"scripts":{"dev":"echo member","build":"echo build"}}"#,
    )
    .unwrap();
    let catalog = Catalog::discover(root.path()).unwrap();
    assert_eq!(parse("pnpm run dev", &catalog), script(root.path(), "dev"));
    assert_shell(&catalog, "pnpm run build");
}

#[test]
fn tolerates_surrounding_and_repeated_whitespace() {
    let (root, catalog) = catalog();
    assert_eq!(
        parse("  pnpm\t run   dev  ", &catalog),
        script(root.path(), "dev")
    );
}

#[test]
fn lists_member_scripts_with_their_package_label() {
    let root = project(r#"{"scripts":{"start":"echo root"},"workspaces":["packages/*"]}"#);
    let packages = root.path().join("packages");
    for (member, manifest) in [
        (
            "a",
            r#"{"name":"@project/named","packageManager":"yarn@4.0.0","scripts":{"dev":"echo a"}}"#,
        ),
        ("b", r#"{"scripts":{"dev":"echo b"}}"#),
    ] {
        let dir = packages.join(member);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("package.json"), manifest).unwrap();
    }
    let catalog = Catalog::discover(root.path()).unwrap();
    assert_eq!(catalog.root(), root.path().canonicalize().unwrap());
    assert_eq!(
        catalog
            .scripts()
            .iter()
            .map(|script| script.display.as_str())
            .collect::<Vec<_>>(),
        [
            "pnpm run start",
            "yarn run dev (@project/named)",
            "pnpm run dev (packages/b)"
        ]
    );
    assert_eq!(
        catalog.scripts()[1].package_dir,
        catalog.root().join("packages/a")
    );
}

#[test]
fn omits_scripts_the_manager_cannot_name() {
    let root = project(r#"{"scripts":{"":"echo empty","--help":"echo dash","dev":"echo dev"}}"#);
    let catalog = Catalog::discover(root.path()).unwrap();
    assert_eq!(catalog.scripts().len(), 1);
    assert_eq!(catalog.scripts()[0].script, "dev");
    assert_shell(&catalog, "pnpm run --help");
}

#[test]
fn reads_a_project_without_a_manifest_as_no_scripts() {
    let root = tempfile::tempdir().unwrap();
    let catalog = Catalog::discover(root.path()).unwrap();
    assert!(catalog.scripts().is_empty());
    assert_shell(&catalog, "npm run dev");
}
