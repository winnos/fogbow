use std::{fs, io, path::Path};

use serde_json::{Value, json};
use tempest_plugins::{
    Capability, Command, Contributes, ContributionKind, Grammar, LanguageServer, Main, Manifest,
    ManifestError, Source, Theme, Version,
};

use crate::support::{plugin_dir, write_manifest};

fn base_manifest() -> Value {
    json!({
        "id": "acme.hello",
        "version": "1.2.0",
        "name": "Hello",
        "engines": { "tempest": "^0.1.0" }
    })
}

fn load(root: &Path) -> Result<Manifest, Vec<ManifestError>> {
    Manifest::load(root, Source::User, &Version::parse("0.1.0").unwrap())
}

fn errors(manifest: &Value) -> Vec<ManifestError> {
    load(plugin_dir(manifest).path()).unwrap_err()
}

fn write_file(root: &Path, path: &str, bytes: &[u8]) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn write_main(root: &Path, path: &str) {
    write_file(root, path, b"executable fixture");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root.join(path), fs::Permissions::from_mode(0o700)).unwrap();
    }
}

fn assert_bad_contribution(errors: &[ManifestError], kind: ContributionKind, index: usize) {
    assert!(
        matches!(
            errors,
            [ManifestError::BadContribution { kind: actual_kind, index: actual_index, reason }]
                if *actual_kind == kind && *actual_index == index && !reason.is_empty()
        ),
        "{errors:?}"
    );
}

#[test]
fn valid_manifest_loads_with_all_fields() {
    let dir = plugin_dir(&json!({
        "id": "acme-dev.hello2",
        "version": "1.2.0",
        "name": "Hello",
        "description": "An example plugin",
        "engines": { "tempest": "^0.1.0" },
        "main": { "command": "bin/hello", "args": ["--hello"] },
        "capabilities": ["notifications"],
        "contributes": {
            "themes": [{ "id": "dark", "label": "Dark", "path": "themes/dark.json" }],
            "grammars": [{
                "language": "sample",
                "extensions": ["xyz"],
                "path": "grammars/sample",
                "highlights": "queries/highlights.scm"
            }],
            "languageServers": [{
                "id": "sample-lsp",
                "languages": ["sample"],
                "command": "bin/server",
                "args": ["--stdio"]
            }],
            "commands": [{ "id": "acme-dev.hello2.greet", "title": "Greet" }]
        }
    }));
    let root = dir.path().canonicalize().unwrap();
    write_main(&root, "bin/hello");
    write_file(&root, "themes/dark.json", br#"{ "accent": "blue" }"#);
    write_file(&root, "grammars/sample", b"grammar bytes");
    write_file(&root, "queries/highlights.scm", b"(word) @text");
    write_file(&root, "bin/server", b"language server bytes");

    let manifest = load(dir.path()).unwrap();
    assert_eq!(manifest.id.as_str(), "acme-dev.hello2");
    assert_eq!(manifest.id.publisher(), "acme-dev");
    assert_eq!(manifest.id.to_string(), "acme-dev.hello2");
    assert_eq!(manifest.version.as_str(), "1.2.0");
    assert_eq!(manifest.name, "Hello");
    assert_eq!(manifest.description.as_deref(), Some("An example plugin"));
    assert_eq!(manifest.engine, "^0.1.0");
    assert_eq!(
        manifest.main,
        Some(Main {
            command: root.join("bin/hello"),
            args: vec!["--hello".into()],
        })
    );
    assert_eq!(manifest.capabilities, [Capability::Notifications].into());
    assert_eq!(Capability::Notifications.as_str(), "notifications");
    assert_eq!(
        manifest.contributes,
        Contributes {
            themes: vec![Theme {
                id: "dark".into(),
                label: "Dark".into(),
                path: root.join("themes/dark.json"),
            }],
            grammars: vec![Grammar {
                language: "sample".into(),
                extensions: vec!["xyz".into()],
                path: root.join("grammars/sample"),
                highlights: Some(root.join("queries/highlights.scm")),
            }],
            language_servers: vec![LanguageServer {
                id: "sample-lsp".into(),
                languages: vec!["sample".into()],
                command: root.join("bin/server"),
                args: vec!["--stdio".into()],
            }],
            commands: vec![Command {
                id: "acme-dev.hello2.greet".into(),
                title: "Greet".into(),
            }],
        }
    );
}

#[test]
fn declarative_plugin_without_main_loads() {
    let dir = plugin_dir(&base_manifest());
    let manifest = load(dir.path()).unwrap();
    assert!(manifest.main.is_none());
    assert!(manifest.description.is_none());
    assert!(manifest.capabilities.is_empty());
    assert_eq!(manifest.contributes, Contributes::default());
}

#[test]
fn malformed_json_reports_line_and_column() {
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "tempest-plugin.json", b"{\n  \"id\": @\n}");
    assert_eq!(
        load(dir.path()).unwrap_err(),
        [ManifestError::Parse { line: 2, column: 9 }]
    );
}

#[test]
fn unknown_field_is_a_parse_error() {
    let mut extra_top_level = base_manifest();
    extra_top_level["typo"] = json!(true);
    let mut extra_engine = base_manifest();
    extra_engine["engines"]["other"] = json!("*");
    let mut extra_main = base_manifest();
    extra_main["main"] = json!({ "command": "bin/hello", "args": [], "typo": true });
    let mut extra_theme = base_manifest();
    extra_theme["contributes"] = json!({
        "themes": [{ "id": "x", "label": "X", "path": "x.json", "typo": true }]
    });
    for manifest in [extra_top_level, extra_engine, extra_main, extra_theme] {
        assert!(matches!(
            errors(&manifest).as_slice(),
            [ManifestError::Parse { .. }]
        ));
    }
}

#[test]
fn manifest_records_must_be_json_objects() {
    let root_array = json!(["acme.hello", "1.2.0", "Hello", null, { "tempest": "*" }]);
    let mut engines_array = base_manifest();
    engines_array["engines"] = json!(["^0.1.0"]);
    let mut main_array = base_manifest();
    main_array["main"] = json!(["bin/hello", []]);
    let mut contributes_array = base_manifest();
    contributes_array["contributes"] = json!([[], [], [], []]);
    let mut theme_array = base_manifest();
    theme_array["contributes"] = json!({ "themes": [["dark", "Dark", "theme.json"]] });
    let mut grammar_array = base_manifest();
    grammar_array["contributes"] = json!({ "grammars": [["sample", ["xyz"], "grammar", null]] });
    let mut server_array = base_manifest();
    server_array["contributes"] = json!({ "languageServers": [["ls", ["sample"], "bin/ls", []]] });
    let mut command_array = base_manifest();
    command_array["contributes"] = json!({ "commands": [["acme.hello.greet", "Greet"]] });
    for manifest in [
        engines_array,
        root_array,
        main_array,
        contributes_array,
        theme_array,
        grammar_array,
        server_array,
        command_array,
    ] {
        assert!(
            matches!(errors(&manifest).as_slice(), [ManifestError::Parse { .. }]),
            "{manifest}"
        );
    }
}

#[test]
fn bad_ids_are_rejected() {
    let mut manifest = base_manifest();
    let overlong = format!("{}.hello", "a".repeat(65));
    for id in [
        "Acme.hello",
        "acme",
        "a.b.c",
        "acme.",
        ".hello",
        "-acme.hello",
        "acme.hello-",
        "acme.hello--world",
        "acme.hello_world",
        &overlong,
    ] {
        manifest["id"] = json!(id);
        assert_eq!(errors(&manifest), [ManifestError::BadId], "{id}");
    }
    manifest["id"] = json!(format!("{}.{}", "a".repeat(64), "0".repeat(64)));
    assert!(load(plugin_dir(&manifest).path()).is_ok());
}

#[test]
fn user_plugin_cannot_claim_the_reserved_publisher() {
    let mut manifest = base_manifest();
    manifest["id"] = json!("tempest.hello");
    let dir = plugin_dir(&manifest);
    let engine = Version::parse("0.1.0").unwrap();
    assert_eq!(load(dir.path()).unwrap_err(), [ManifestError::ReservedId]);
    let bundled = Manifest::load(dir.path(), Source::Bundled, &engine).unwrap();
    assert_eq!(bundled.id.as_str(), "tempest.hello");
}

#[test]
fn non_strict_versions_are_rejected() {
    let mut manifest = base_manifest();
    for version in [
        "v1.2.3",
        "V1.2.3",
        " 1.2.3",
        "1.2.3 ",
        "v 1.2.3",
        "01.2.3",
        "1.02.3",
        "1.2.03",
        "1.2.3.4",
        "1.2.3 garbage",
        "1.2.3alpha",
        "1.2.3-01",
        "1.2.3-",
        "1.2.3+",
        "1.2.3-a..b",
        "1.2.3+a+b",
        "1.2.3-a_b",
        "1.2.3+a..b",
        "1.2.3+a_b",
        "1.2",
        "1",
        "=1.2.3",
        "1.2.x",
        "",
        "1.2.3-0123456789012345678901234",
    ] {
        manifest["version"] = json!(version);
        assert_eq!(
            errors(&manifest),
            [ManifestError::BadVersion],
            "{version:?}"
        );
    }
}

#[test]
fn versions_with_build_metadata_are_accepted() {
    let mut manifest = base_manifest();
    for version in [
        "1.2.3+001",
        "1.2.3-rc.1+exp.sha.5114f85",
        "1.2.3--",
        "1.2.3-0a",
    ] {
        manifest["version"] = json!(version);
        assert_eq!(
            load(plugin_dir(&manifest).path()).unwrap().version.as_str(),
            version
        );
    }
}

#[test]
fn bad_engine_range_is_rejected() {
    let mut manifest = base_manifest();
    for range in ["not a range", "", " \t"] {
        manifest["engines"]["tempest"] = json!(range);
        assert_eq!(
            errors(&manifest),
            [ManifestError::BadEngineRange],
            "{range:?}"
        );
    }
}

#[test]
fn incompatible_engine_is_rejected() {
    let dir = plugin_dir(&base_manifest());
    for version in ["0.2.0", "0.1.0-dev"] {
        let engine = Version::parse(version).unwrap();
        assert_eq!(
            Manifest::load(dir.path(), Source::User, &engine).unwrap_err(),
            [ManifestError::IncompatibleEngine]
        );
    }
}

#[test]
fn compatible_engine_ranges_are_accepted() {
    let mut manifest = base_manifest();
    for range in ["^0.1.0", ">=0.1.0 <0.3.0", "^9.0.0 || ^0.1.0"] {
        manifest["engines"]["tempest"] = json!(range);
        assert_eq!(load(plugin_dir(&manifest).path()).unwrap().engine, range);
    }
}

#[test]
fn unknown_capability_is_rejected() {
    let mut manifest = base_manifest();
    manifest["capabilities"] = json!(["notifications", "Notifications", "terminal"]);
    assert_eq!(
        errors(&manifest),
        [
            ManifestError::UnknownCapability("Notifications".into()),
            ManifestError::UnknownCapability("terminal".into())
        ]
    );
}

#[test]
fn main_must_stay_inside_the_plugin_and_be_executable() {
    let mut manifest = base_manifest();
    manifest["main"] = json!({ "command": "bin/hello", "args": [] });
    let dir = plugin_dir(&manifest);
    let root = dir.path();
    write_main(root, "bin/hello");
    assert!(load(root).is_ok());

    let absolute = root.join("bin/hello");
    let outside = [
        absolute.to_str().unwrap(),
        "bin/../bin/hello",
        "bin/./hello",
        "",
    ];
    #[cfg(unix)]
    {
        let external = tempfile::tempdir().unwrap();
        write_main(external.path(), "hello");
        std::os::unix::fs::symlink(external.path().join("hello"), root.join("escape")).unwrap();
        manifest["main"]["command"] = json!("escape");
        write_manifest(root, &manifest);
        assert_eq!(
            load(root).unwrap_err(),
            [ManifestError::PathOutsidePlugin {
                path: "escape".into()
            }]
        );
    }
    for path in outside {
        manifest["main"]["command"] = json!(path);
        write_manifest(root, &manifest);
        assert_eq!(
            load(root).unwrap_err(),
            [ManifestError::PathOutsidePlugin { path: path.into() }]
        );
    }

    for path in ["missing", "bin"] {
        manifest["main"]["command"] = json!(path);
        write_manifest(root, &manifest);
        assert_eq!(load(root).unwrap_err(), [ManifestError::MainNotExecutable]);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(absolute, fs::Permissions::from_mode(0o600)).unwrap();
        manifest["main"]["command"] = json!("bin/hello");
        write_manifest(root, &manifest);
        assert_eq!(load(root).unwrap_err(), [ManifestError::MainNotExecutable]);
    }
}

#[test]
fn theme_must_be_a_json_object_inside_the_plugin() {
    let mut manifest = base_manifest();
    manifest["contributes"] = json!({
        "themes": [{ "id": "dark", "label": "Dark", "path": "theme.json" }]
    });
    let dir = plugin_dir(&manifest);
    let root = dir.path();
    assert_bad_contribution(&load(root).unwrap_err(), ContributionKind::Themes, 0);
    for bytes in [b"[]".as_slice(), b"{"] {
        write_file(root, "theme.json", bytes);
        assert_bad_contribution(&load(root).unwrap_err(), ContributionKind::Themes, 0);
    }
    write_file(root, "theme.json", b"{}");
    assert_eq!(load(root).unwrap().contributes.themes.len(), 1);
    manifest["contributes"]["themes"][0]["path"] = json!("../theme.json");
    write_manifest(root, &manifest);
    assert_eq!(
        load(root).unwrap_err(),
        [ManifestError::PathOutsidePlugin {
            path: "../theme.json".into()
        }]
    );
}

#[test]
fn grammar_files_must_exist_inside_the_plugin() {
    let mut manifest = base_manifest();
    manifest["contributes"] = json!({
        "grammars": [{
            "language": "sample", "extensions": ["xyz"], "path": "grammar", "highlights": "queries"
        }]
    });
    let dir = plugin_dir(&manifest);
    let root = dir.path();
    assert!(matches!(
        load(root).unwrap_err().as_slice(),
        [
            ManifestError::BadContribution {
                kind: ContributionKind::Grammars,
                index: 0,
                ..
            },
            ManifestError::BadContribution {
                kind: ContributionKind::Grammars,
                index: 0,
                ..
            },
        ]
    ));
    write_file(root, "grammar", b"grammar bytes");
    assert_bad_contribution(&load(root).unwrap_err(), ContributionKind::Grammars, 0);
    write_file(root, "queries", b"queries");
    assert_eq!(load(root).unwrap().contributes.grammars.len(), 1);
    for field in ["path", "highlights"] {
        let mut invalid = manifest.clone();
        invalid["contributes"]["grammars"][0][field] = json!("../outside");
        write_manifest(root, &invalid);
        assert_eq!(
            load(root).unwrap_err(),
            [ManifestError::PathOutsidePlugin {
                path: "../outside".into()
            }]
        );
    }
}

#[test]
fn language_server_command_must_stay_inside_the_plugin() {
    let mut manifest = base_manifest();
    manifest["contributes"] = json!({
        "languageServers": [{ "id": "ls", "languages": ["sample"], "command": "bin/ls", "args": [] }]
    });
    let dir = plugin_dir(&manifest);
    let root = dir.path();
    assert_bad_contribution(
        &load(root).unwrap_err(),
        ContributionKind::LanguageServers,
        0,
    );
    write_file(root, "bin/ls", b"language server bytes");
    assert_eq!(load(root).unwrap().contributes.language_servers.len(), 1);
    manifest["contributes"]["languageServers"][0]["command"] = json!("../bin/ls");
    write_manifest(root, &manifest);
    assert_eq!(
        load(root).unwrap_err(),
        [ManifestError::PathOutsidePlugin {
            path: "../bin/ls".into()
        }]
    );
}

#[test]
fn command_ids_must_start_with_the_plugin_id() {
    let mut manifest = base_manifest();
    manifest["contributes"] = json!({
        "commands": [
            { "id": "acme.hello.greet", "title": "Greet" },
            { "id": "acme.helloworld.run", "title": "Run" }
        ]
    });
    assert_bad_contribution(&errors(&manifest), ContributionKind::Commands, 1);
}

#[test]
fn unknown_contribution_kind_is_rejected() {
    let mut manifest = base_manifest();
    manifest["contributes"] = json!({ "languages": [] });
    assert!(matches!(
        errors(&manifest).as_slice(),
        [ManifestError::Parse { .. }]
    ));
}

#[test]
fn several_errors_are_reported_together() {
    let dir = plugin_dir(&json!({
        "id": "bad",
        "version": "1.2",
        "name": "Broken",
        "engines": { "tempest": "^9.0.0" },
        "capabilities": ["storage"],
        "main": { "command": "missing", "args": [] },
        "contributes": { "themes": [{ "id": "x", "label": "X", "path": "../outside" }] }
    }));
    assert_eq!(
        load(dir.path()).unwrap_err(),
        [
            ManifestError::BadId,
            ManifestError::BadVersion,
            ManifestError::IncompatibleEngine,
            ManifestError::UnknownCapability("storage".into()),
            ManifestError::MainNotExecutable,
            ManifestError::PathOutsidePlugin {
                path: "../outside".into()
            }
        ]
    );
}

#[test]
fn manifest_json_is_capped_at_one_mib() {
    let dir = plugin_dir(&base_manifest());
    let mut bytes = serde_json::to_vec(&base_manifest()).unwrap();
    bytes.resize(1024 * 1024, b' ');
    write_file(dir.path(), "tempest-plugin.json", &bytes);
    assert!(load(dir.path()).is_ok());
    bytes.push(b' ');
    write_file(dir.path(), "tempest-plugin.json", &bytes);
    assert_eq!(
        load(dir.path()).unwrap_err(),
        [ManifestError::Unreadable(io::ErrorKind::InvalidData)]
    );
}

#[test]
fn theme_json_is_capped_at_one_mib() {
    let mut manifest = base_manifest();
    manifest["contributes"] = json!({
        "themes": [{ "id": "dark", "label": "Dark", "path": "theme.json" }]
    });
    let dir = plugin_dir(&manifest);
    let mut bytes = b"{}".to_vec();
    bytes.resize(1024 * 1024, b' ');
    write_file(dir.path(), "theme.json", &bytes);
    assert!(load(dir.path()).is_ok());
    bytes.push(b' ');
    write_file(dir.path(), "theme.json", &bytes);
    assert_bad_contribution(&load(dir.path()).unwrap_err(), ContributionKind::Themes, 0);
}
