use std::fs;

use tempest_audit::{DependencySection, ManifestError, read_declared_dependencies};

#[test]
fn reads_every_dependency_section() {
    let package = tempfile::tempdir().unwrap();
    fs::write(
        package.path().join("package.json"),
        r#"{
            "name": "example",
            "dependencies": {"@scope/runtime": "^1.0.0"},
            "devDependencies": {"dev-tool": "~2.3.4"},
            "optionalDependencies": {"optional": "*"},
            "peerDependencies": {"peer": "workspace:^"}
        }"#,
    )
    .unwrap();

    let dependencies = read_declared_dependencies(package.path()).unwrap();
    assert_eq!(dependencies.len(), 4);
    for (name, section, declared) in [
        ("@scope/runtime", DependencySection::Dependencies, "^1.0.0"),
        ("dev-tool", DependencySection::Dev, "~2.3.4"),
        ("optional", DependencySection::Optional, "*"),
        ("peer", DependencySection::Peer, "workspace:^"),
    ] {
        let dependency = &dependencies[name];
        assert_eq!(dependency.name, name);
        assert_eq!(dependency.section, section);
        assert_eq!(dependency.declared, declared);
    }
}

#[test]
fn prefers_the_first_section_for_a_repeated_name() {
    let package = tempfile::tempdir().unwrap();
    fs::write(
        package.path().join("package.json"),
        r#"{
            "peerDependencies": {"shared": "^4", "other": "^4"},
            "optionalDependencies": {"shared": "^3", "other": "^3"},
            "devDependencies": {"shared": "^2", "other": "^2"},
            "dependencies": {"shared": "^1"}
        }"#,
    )
    .unwrap();
    let dependencies = read_declared_dependencies(package.path()).unwrap();
    assert_eq!(dependencies.len(), 2);
    assert_eq!(
        dependencies["shared"].section,
        DependencySection::Dependencies
    );
    assert_eq!(dependencies["shared"].declared, "^1");
    assert_eq!(dependencies["other"].section, DependencySection::Dev);
    assert_eq!(dependencies["other"].declared, "^2");
}

#[test]
fn rejects_an_oversized_manifest() {
    let package = tempfile::tempdir().unwrap();
    let mut manifest = vec![b' '; 1024 * 1024 - 2];
    manifest.extend_from_slice(b"{}");
    let path = package.path().join("package.json");
    fs::write(&path, &manifest).unwrap();
    assert!(
        read_declared_dependencies(package.path())
            .unwrap()
            .is_empty()
    );
    manifest.push(b' ');
    fs::write(path, manifest).unwrap();
    assert!(matches!(
        read_declared_dependencies(package.path()),
        Err(ManifestError::TooLarge)
    ));
}

#[test]
fn rejects_malformed_json() {
    let package = tempfile::tempdir().unwrap();
    fs::write(package.path().join("package.json"), "{invalid}").unwrap();
    assert!(matches!(
        read_declared_dependencies(package.path()),
        Err(ManifestError::Json(_))
    ));
}
