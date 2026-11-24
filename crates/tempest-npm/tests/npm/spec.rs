use tempest_npm::{Installed, SpecKind};

use super::{DEFAULT_REGISTRY, Fixture};

#[test]
fn workspace_file_link_git_and_url_specs_are_not_registry() {
    let fixture = Fixture::new();
    fixture.seed(DEFAULT_REGISTRY, "pkg", &["1.2.3"], &[("latest", "1.2.3")]);
    fixture.manifest("node_modules/pkg/package.json", r#"{"version":"3.0.0"}"#);
    for declared in [
        "workspace:*",
        "file:../pkg",
        "link:../pkg",
        "portal:../pkg",
        "git+ssh://git.example.test/pkg",
        "git://git.example.test/pkg",
        "http://example.test/pkg",
        "https://example.test/pkg",
        "github:user/repo",
    ] {
        let manifest = fixture.dependency("pkg", declared);
        let hints = fixture.hints(&manifest).unwrap();
        let hint = &hints[0];
        assert_eq!(hint.spec, SpecKind::NotRegistry, "{declared}");
        assert_eq!(hint.latest, None, "{declared}");
        assert_eq!(hint.compatible, None, "{declared}");
        assert_eq!(
            hint.installed,
            Installed::Version {
                version: "3.0.0".into(),
                satisfies: Some(true)
            }
        );
    }
}

#[test]
fn github_shorthand_is_not_registry() {
    let fixture = Fixture::new();
    let manifest = fixture.dependency("pkg", "user/repo#v1");
    assert_eq!(
        fixture.hints(&manifest).unwrap()[0].spec,
        SpecKind::NotRegistry
    );
}

#[test]
fn npm_alias_looks_up_the_target_package() {
    let fixture = Fixture::new();
    let manifest = fixture.dependency("alias", "npm:@scope/target@^1");
    fixture.seed(
        DEFAULT_REGISTRY,
        "alias",
        &["9.0.0"],
        &[("latest", "9.0.0")],
    );
    fixture.user_npmrc("@scope:registry=https://scoped.example.test/");
    fixture.seed(
        "https://scoped.example.test/",
        "@scope/target",
        &["1.9.0", "2.0.0"],
        &[("latest", "2.0.0")],
    );
    fixture.manifest("node_modules/alias/package.json", r#"{"version":"1.9.0"}"#);
    let hints = fixture.hints(&manifest).unwrap();
    let hint = &hints[0];
    assert_eq!(
        hint.spec,
        SpecKind::Alias {
            target: "@scope/target".into()
        }
    );
    assert_eq!(hint.latest.as_deref(), Some("2.0.0"));
    assert_eq!(hint.compatible.as_deref(), Some("1.9.0"));
    assert_eq!(
        hint.installed,
        Installed::Version {
            version: "1.9.0".into(),
            satisfies: Some(true)
        }
    );
    assert!(hint.private_registry);
    assert!(!hint.upgrade_fix_allowed);
}

#[test]
fn dist_tag_resolves_through_dist_tags() {
    let fixture = Fixture::new();
    let manifest = fixture.dependency("pkg", "next");
    fixture.seed(
        DEFAULT_REGISTRY,
        "pkg",
        &["1.5.0", "2.0.0-beta.1"],
        &[("latest", "1.5.0"), ("next", "2.0.0-beta.1")],
    );
    let hints = fixture.hints(&manifest).unwrap();
    let hint = &hints[0];
    assert_eq!(hint.spec, SpecKind::Tag);
    assert_eq!(hint.latest.as_deref(), Some("1.5.0"));
    assert_eq!(hint.compatible.as_deref(), Some("2.0.0-beta.1"));
}

#[test]
fn semver_table_matches_node_semver() {
    let fixture = Fixture::new();
    let rows: [(&str, &[&str], Option<&str>); 11] = [
        ("^1.2.3", &["1.2.3", "1.9.0", "2.0.0"], Some("1.9.0")),
        ("~1.2.3", &["1.2.3", "1.2.9", "1.3.0"], Some("1.2.9")),
        ("^0.2.3", &["0.2.3", "0.2.9", "0.3.0"], Some("0.2.9")),
        ("^0.0.3", &["0.0.3", "0.0.4"], Some("0.0.3")),
        ("1.x", &["1.0.0", "1.5.0", "2.0.0"], Some("1.5.0")),
        ("*", &["1.0.0", "2.0.0-beta.1"], Some("1.0.0")),
        (">=1.0.0 <2", &["1.9.9", "2.0.0"], Some("1.9.9")),
        ("1.2.3 - 1.4", &["1.2.3", "1.4.9", "1.5.0"], Some("1.4.9")),
        (
            ">=1.0.0-beta.1 <1.0.0",
            &["1.0.0-beta.2", "1.0.0-rc.1"],
            Some("1.0.0-rc.1"),
        ),
        (
            "1.2.x || >=2.0.0-beta",
            &["1.2.9", "1.3.0", "2.0.0-beta.3"],
            Some("2.0.0-beta.3"),
        ),
        ("^2.0.0", &["1.9.9"], None),
    ];
    for (range, versions, expected) in rows {
        let manifest = fixture.dependency("pkg", range);
        fixture.seed(DEFAULT_REGISTRY, "pkg", versions, &[]);
        let hints = fixture.hints(&manifest).unwrap();
        assert_eq!(hints[0].spec, SpecKind::Range, "{range}");
        assert_eq!(hints[0].compatible.as_deref(), expected, "{range}");
    }
}
