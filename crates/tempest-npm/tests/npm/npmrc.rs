use std::sync::Arc;

use tempest_project::TrustStore;

use super::{DEFAULT_REGISTRY, Fixture};

const USER_REGISTRY: &str = "https://user.example.test/";
const PROJECT_REGISTRY: &str = "https://project.example.test/";

fn seed_registries(fixture: &Fixture) {
    for (registry, version) in [
        (DEFAULT_REGISTRY, "1.0.0"),
        (USER_REGISTRY, "2.0.0"),
        (PROJECT_REGISTRY, "3.0.0"),
    ] {
        fixture.seed(registry, "pkg", &[version], &[("latest", version)]);
    }
}

#[test]
fn user_npmrc_is_read_for_an_untrusted_project() {
    let fixture = Fixture::new();
    let manifest = fixture.dependency("pkg", "*");
    seed_registries(&fixture);
    fixture.user_npmrc("registry=https://user.example.test/");
    assert!(!fixture.trust.is_trusted(&fixture.root));
    assert_eq!(
        fixture.hints(&manifest).unwrap()[0].latest.as_deref(),
        Some("2.0.0")
    );
}

#[test]
fn project_npmrc_is_ignored_when_the_root_is_untrusted() {
    let mut fixture = Fixture::new();
    let manifest = fixture.dependency("pkg", "*");
    seed_registries(&fixture);
    fixture.trust.trust(&fixture.root).unwrap();
    std::fs::remove_file(fixture.trust.directory().join("trust.json")).unwrap();
    fixture.manifest(".npmrc", "registry=https://project.example.test/");
    assert_eq!(
        fixture.hints(&manifest).unwrap()[0].latest.as_deref(),
        Some("1.0.0")
    );
}

#[test]
fn project_npmrc_overrides_the_user_file_when_trusted() {
    let fixture = Fixture::new();
    let manifest = fixture.dependency("pkg", "*");
    seed_registries(&fixture);
    fixture.user_npmrc("registry=https://user.example.test/");
    fixture.manifest(".npmrc", "registry=https://project.example.test/");
    TrustStore::load(fixture.trust.directory())
        .trust(&fixture.root)
        .unwrap();
    assert_eq!(
        fixture.hints(&manifest).unwrap()[0].latest.as_deref(),
        Some("3.0.0")
    );
}

#[test]
fn nearer_project_npmrc_wins() {
    let mut fixture = Fixture::new();
    let manifest = fixture.manifest("sub/package.json", r#"{"dependencies":{"pkg":"*"}}"#);
    seed_registries(&fixture);
    fixture.trust.trust(&fixture.root).unwrap();
    fixture.manifest(".npmrc", "registry=https://project.example.test/");
    fixture.manifest("sub/.npmrc", "registry=https://user.example.test/");
    assert_eq!(
        fixture.hints(&manifest).unwrap()[0].latest.as_deref(),
        Some("2.0.0")
    );
}

#[test]
fn scoped_registry_applies_only_to_its_scope() {
    let fixture = Fixture::new();
    let manifest = fixture.manifest(
        "package.json",
        r#"{"dependencies":{"@mine/pkg":"*", "pkg":"*", "@other/pkg":"*"}}"#,
    );
    fixture.user_npmrc("@mine:registry=https://project.example.test/");
    fixture.seed(
        PROJECT_REGISTRY,
        "@mine/pkg",
        &["3.0.0"],
        &[("latest", "3.0.0")],
    );
    fixture.seed(DEFAULT_REGISTRY, "pkg", &["1.0.0"], &[("latest", "1.0.0")]);
    fixture.seed(
        DEFAULT_REGISTRY,
        "@other/pkg",
        &["1.0.0"],
        &[("latest", "1.0.0")],
    );
    let hints = fixture.hints(&manifest).unwrap();
    assert_eq!(hints[0].latest.as_deref(), Some("3.0.0"));
    assert!(hints[0].private_registry);
    for hint in &hints[1..] {
        assert_eq!(hint.latest.as_deref(), Some("1.0.0"));
        assert!(!hint.private_registry);
    }
}

#[test]
fn env_placeholder_is_expanded_from_the_supplied_environment() {
    let mut fixture = Fixture::new();
    let manifest = fixture.dependency("pkg", "*");
    seed_registries(&fixture);
    let host = String::from("user.example.test");
    fixture.options.env = Arc::new(move |name| (name == "REGISTRY_HOST").then(|| host.clone()));
    fixture.user_npmrc("registry=https://${REGISTRY_HOST}");
    assert_eq!(
        fixture.hints(&manifest).unwrap()[0].latest.as_deref(),
        Some("2.0.0")
    );
}

#[test]
fn comments_and_blank_lines_are_skipped() {
    let fixture = Fixture::new();
    let manifest = fixture.dependency("pkg", "*");
    seed_registries(&fixture);
    fixture.user_npmrc(
        "\n\t registry = https://user.example.test/ ; trailing note\n\n  \
        ; registry=https://project.example.test/\n  # registry=https://registry.npmjs.org/\n",
    );
    assert_eq!(
        fixture.hints(&manifest).unwrap()[0].latest.as_deref(),
        Some("2.0.0")
    );
}

#[test]
fn non_default_registry_marks_hints_private_and_disables_upgrade_fixes() {
    let fixture = Fixture::new();
    let manifest = fixture.dependency("pkg", "*");
    seed_registries(&fixture);
    fixture.user_npmrc("registry=https://project.example.test/");
    let hints = fixture.hints(&manifest).unwrap();
    assert_eq!(hints[0].latest.as_deref(), Some("3.0.0"));
    assert!(hints[0].private_registry);
    assert!(!hints[0].upgrade_fix_allowed);
}

#[test]
fn default_registry_allows_upgrade_fixes() {
    let fixture = Fixture::new();
    let manifest = fixture.dependency("pkg", "*");
    let hints = fixture.hints(&manifest).unwrap();
    assert!(!hints[0].private_registry);
    assert!(hints[0].upgrade_fix_allowed);
}
