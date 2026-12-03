use tempest_npm::Installed;

use super::Fixture;

fn installed(lockfile: &str, manifest: &str) -> (Installed, Option<String>) {
    let fixture = Fixture::new();
    fixture.manifest("package-lock.json", lockfile);
    let source = r#"{"dependencies":{"pkg":"^1.0.0"}}"#;
    let path = fixture.manifest(manifest, source);
    let hint = fixture
        .source_hints(&fixture.service(), &path, source)
        .remove(0);
    (hint.installed, hint.latest)
}

#[test]
fn resolved_version_comes_from_packages_node_modules() {
    let (version, _) = installed(
        r#"{"lockfileVersion":3,"packages":{
            "node_modules/pkg":{"version":"1.1.0"},
            "apps/worker/node_modules/pkg":{"version":"1.2.0"}
        }}"#,
        "apps/worker/package.json",
    );
    assert_eq!(
        version,
        Installed::Version {
            version: "1.2.0".into(),
            satisfies: Some(true)
        }
    );
}

#[test]
fn a_lockfile_never_supplies_latest() {
    let (version, latest) = installed(
        r#"{"lockfileVersion":3,"packages":{"node_modules/pkg":{"version":"2.0.0"}}}"#,
        "package.json",
    );
    assert!(matches!(version, Installed::Version { .. }));
    assert!(latest.is_none());
}

#[test]
fn v1_dependencies_shape_is_read() {
    let (version, _) = installed(
        r#"{"lockfileVersion":1,"dependencies":{"pkg":{"version":"1.3.0"}}}"#,
        "package.json",
    );
    assert_eq!(
        version,
        Installed::Version {
            version: "1.3.0".into(),
            satisfies: Some(true)
        }
    );
}
