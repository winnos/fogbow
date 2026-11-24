use tempest_npm::Installed;

use super::Fixture;

#[test]
fn installed_version_is_read_from_node_modules() {
    let fixture = Fixture::new();
    let manifest = fixture.dependency("@scope/pkg", "^1.0.0");
    fixture.manifest(
        "node_modules/@scope/pkg/package.json",
        r#"{"version":"1.4.0"}"#,
    );
    assert_eq!(
        fixture.hints(&manifest).unwrap()[0].installed,
        Installed::Version {
            version: "1.4.0".into(),
            satisfies: Some(true)
        }
    );
}

#[test]
fn installed_version_that_misses_the_range_is_flagged() {
    let fixture = Fixture::new();
    let manifest = fixture.dependency("pkg", "^1.0.0");
    fixture.manifest("node_modules/pkg/package.json", r#"{"version":"2.0.0"}"#);
    assert_eq!(
        fixture.hints(&manifest).unwrap()[0].installed,
        Installed::Version {
            version: "2.0.0".into(),
            satisfies: Some(false)
        }
    );
}

#[test]
fn missing_package_is_not_installed() {
    let fixture = Fixture::new();
    let manifest = fixture.dependency("pkg", "latest");
    assert_eq!(
        fixture.hints(&manifest).unwrap()[0].installed,
        Installed::NotInstalled
    );
}

#[test]
fn hoisted_package_is_found_in_a_parent_node_modules_inside_the_root() {
    let fixture = Fixture::new();
    let manifest = fixture.manifest(
        "packages/app/package.json",
        r#"{"dependencies":{"pkg":"^1"}}"#,
    );
    fixture.manifest("node_modules/pkg/package.json", r#"{"version":"1.5.0"}"#);
    assert_eq!(
        fixture.hints(&manifest).unwrap()[0].installed,
        Installed::Version {
            version: "1.5.0".into(),
            satisfies: Some(true)
        }
    );
}

#[test]
fn node_modules_above_the_project_root_is_not_read() {
    let fixture = Fixture::new();
    let manifest = fixture.dependency("pkg", "*");
    let outside = fixture.manifest("../node_modules/pkg/package.json", r#"{"version":"1.2.3"}"#);
    assert_eq!(
        fixture.hints(&manifest).unwrap()[0].installed,
        Installed::NotInstalled
    );

    #[cfg(unix)]
    {
        let link = fixture.root.join("node_modules");
        std::os::unix::fs::symlink(outside.parent().unwrap().parent().unwrap(), link).unwrap();
        assert_eq!(
            fixture.hints(&manifest).unwrap()[0].installed,
            Installed::NotInstalled
        );
    }
}

#[test]
fn installed_tag_satisfaction_requires_the_cached_tag_version() {
    for (declared, registry_package) in [("next", "pkg"), ("npm:target@next", "target")] {
        let fixture = Fixture::new();
        let manifest = fixture.dependency("pkg", declared);
        fixture.manifest("node_modules/pkg/package.json", r#"{"version":"1.5.0"}"#);
        let satisfaction = || {
            let hints = fixture.hints(&manifest).unwrap();
            let Installed::Version { version, satisfies } = &hints[0].installed else {
                panic!("expected the installed package for {declared}");
            };
            assert_eq!(version, "1.5.0");
            *satisfies
        };

        fixture.seed(
            super::DEFAULT_REGISTRY,
            registry_package,
            &["1.5.0", "2.0.0-beta.1"],
            &[("next", "2.0.0-beta.1")],
        );
        assert_eq!(satisfaction(), Some(false), "{declared}");

        fixture.seed(
            super::DEFAULT_REGISTRY,
            registry_package,
            &["1.5.0"],
            &[("next", "1.5.0")],
        );
        assert_eq!(satisfaction(), Some(true), "{declared}");

        fixture.seed(
            super::DEFAULT_REGISTRY,
            registry_package,
            &["1.5.0"],
            &[("latest", "1.5.0")],
        );
        assert_eq!(satisfaction(), None, "{declared}");
    }
}
