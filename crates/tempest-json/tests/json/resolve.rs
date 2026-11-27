use std::{
    fs,
    path::Path,
    time::{Duration, SystemTime},
};

use tempest_json::{Mapping, Mappings, Mode, Resolver, SchemaSource, Severity, parse, validate};

const CUSTOM: &str = "https://tempest.test/schema.json";
const PACKAGE: &str = "https://json.schemastore.org/package.json";
const CONFIG: &str = "https://json.schemastore.org/tsconfig";
const BABEL: &str = "https://json.schemastore.org/babelrc.json";
const VSCODE_LAUNCH: &str = "tempest://schemas/vscode-launch.json";
const ROOT: &str = "/project";

fn mapping(pattern: &str, schema: &str) -> Mapping {
    Mapping {
        pattern: pattern.into(),
        schema: schema.into(),
    }
}

#[test]
fn explicit_schema_accepts_catalogue_aliases_and_registered_urls() {
    let mut resolver = Resolver::new();
    let custom = resolver.add_schema(CUSTOM, "{}").unwrap();
    let mappings = Mappings {
        project: vec![mapping("*.json", PACKAGE)],
        user: vec![],
    };
    for (uri, registered) in [
        (
            "http://www.schemastore.org/tsconfig.json#",
            resolver.schemas().lookup(CONFIG).unwrap(),
        ),
        (
            "https://json.schemastore.org/tsconfig",
            resolver.schemas().lookup(CONFIG).unwrap(),
        ),
        (CUSTOM, custom),
    ] {
        let text = format!(r#"{{"$schema":"{uri}"}}"#);
        let document = parse(&text, Mode::Json);
        let resolved = resolver.resolve(
            Path::new("package.json"),
            Path::new(ROOT),
            &document,
            &mappings,
        );
        assert_eq!(resolved.schema, Some(registered));
        assert_eq!(resolved.source, Some(SchemaSource::Document));
        assert_eq!(resolved.uri.as_deref(), Some(uri));
        assert!(resolved.diagnostics.is_empty());
    }
}

#[test]
fn project_mapping_wins_silently_and_glob_slashes_match_relative_paths() {
    let mut resolver = Resolver::new();
    let document = parse("{}", Mode::Json);
    let mut mappings = Mappings {
        project: vec![mapping("configs/*.json", CONFIG)],
        user: vec![mapping(
            "package.json",
            "https://json.schemastore.org/jsconfig.json",
        )],
    };
    let root = Path::new(ROOT);
    let path = root.join("configs/package.json");
    let resolved = resolver.resolve(&path, root, &document, &mappings);
    assert_eq!(resolved.source, Some(SchemaSource::ProjectMapping));
    assert_eq!(resolved.schema, resolver.schemas().lookup(CONFIG));
    assert!(resolved.schema.is_some());
    assert!(resolved.diagnostics.is_empty());

    let deeper = root.join("configs/nested/package.json");
    let resolved = resolver.resolve(&deeper, root, &document, &mappings);
    assert_eq!(resolved.source, Some(SchemaSource::UserMapping));
    assert!(resolved.diagnostics.is_empty());

    mappings.user.clear();
    let resolved = resolver.resolve(&deeper, root, &document, &mappings);
    assert_eq!(resolved.source, Some(SchemaSource::Catalogue));
    assert_eq!(resolved.uri.as_deref(), Some(PACKAGE));
    assert!(resolved.diagnostics.is_empty());
}

#[test]
fn invalid_globs_are_skipped_and_only_different_matches_in_the_winning_tier_warn() {
    let mut resolver = Resolver::new();
    let doc = parse("{}", Mode::Json);
    let mappings = Mappings {
        project: vec![
            mapping("[", PACKAGE),
            mapping("*.json", CONFIG),
            mapping("package.json", CONFIG),
            mapping("package.json", PACKAGE),
            mapping("package.json", "https://json.schemastore.org/jsconfig.json"),
        ],
        user: vec![mapping("*.json", PACKAGE), mapping("*.json", CONFIG)],
    };
    let resolved = resolver.resolve(Path::new("package.json"), Path::new(ROOT), &doc, &mappings);
    assert_eq!(resolved.source, Some(SchemaSource::ProjectMapping));
    assert_eq!(resolved.schema, resolver.schemas().lookup(CONFIG));
    assert!(resolved.schema.is_some());
    assert_eq!(resolved.diagnostics.len(), 2, "{resolved:?}");
    assert!(
        resolved
            .diagnostics
            .iter()
            .all(|d| d.severity == Severity::Warning && d.range == (0..0))
    );
    assert!(resolved.diagnostics[0].message.contains("["));
    let conflict = &resolved.diagnostics[1].message;
    assert!(conflict.contains(CONFIG) && conflict.contains(PACKAGE));
}

#[test]
fn unavailable_targets_never_fall_through_and_meta_schema_is_quiet() {
    let mut resolver = Resolver::new();
    let root = Path::new(ROOT);
    let path = Path::new("package.json");
    let mappings = Mappings {
        project: vec![mapping("*.json", PACKAGE)],
        user: vec![],
    };
    let source = r#"{"$schema":"https://unavailable.test/schema.json"}"#;
    let resolved = resolver.resolve(path, root, &parse(source, Mode::Json), &mappings);
    assert_eq!(resolved.source, Some(SchemaSource::Document));
    assert!(resolved.schema.is_none());
    assert_eq!(resolved.diagnostics.len(), 1, "{resolved:?}");
    let info = &resolved.diagnostics[0];
    assert_eq!(info.severity, Severity::Info);
    assert!(info.message.contains("schema not available offline"));
    assert_eq!(
        &source[info.range.clone()],
        r#""https://unavailable.test/schema.json""#
    );

    let source = r#"{"$schema":"http://json-schema.org/draft-07/schema#"}"#;
    let resolved = resolver.resolve(path, root, &parse(source, Mode::Json), &mappings);
    assert_eq!(resolved.source, Some(SchemaSource::Document));
    assert!(resolved.schema.is_none() && resolved.diagnostics.is_empty());

    let mappings = Mappings {
        project: vec![mapping("*.json", "https://unavailable.test/schema.json")],
        user: vec![],
    };
    let resolved = resolver.resolve(path, root, &parse("{}", Mode::Json), &mappings);
    assert_eq!(resolved.source, Some(SchemaSource::ProjectMapping));
    assert!(resolved.schema.is_none());
    assert_eq!(resolved.diagnostics[0].range, 0..0);
}

#[test]
fn catalogue_matches_each_filename_once() {
    use globset::Glob;

    let mut resolver = Resolver::new();
    let doc = parse("{}", Mode::Json);
    for (file, expected) in [
        ("package.json", PACKAGE),
        ("tsconfig.json", CONFIG),
        ("tsconfig.app.json", CONFIG),
        (
            "jsconfig.json",
            "https://json.schemastore.org/jsconfig.json",
        ),
        (".eslintrc", "https://json.schemastore.org/eslintrc.json"),
        (
            ".eslintrc.json",
            "https://json.schemastore.org/eslintrc.json",
        ),
        (".prettierrc", "https://www.schemastore.org/prettierrc.json"),
        (
            ".prettierrc.json",
            "https://www.schemastore.org/prettierrc.json",
        ),
        (".babelrc", BABEL),
        (".babelrc.json", BABEL),
        ("babel.config.json", BABEL),
        (".vscode/launch.json", VSCODE_LAUNCH),
        (".vscode/tasks.json", "tempest://schemas/vscode-tasks.json"),
        (
            ".vscode/extensions.json",
            "tempest://schemas/vscode-extensions.json",
        ),
    ] {
        let bundle_matches: Vec<_> = tempest_json::bundled()
            .iter()
            .filter(|schema| {
                schema.file_patterns.iter().any(|pattern| {
                    let name = if pattern.contains('/') {
                        file
                    } else {
                        Path::new(file).file_name().unwrap().to_str().unwrap()
                    };
                    Glob::new(pattern).unwrap().compile_matcher().is_match(name)
                })
            })
            .map(|schema| schema.uri)
            .collect();
        assert_eq!(bundle_matches, [expected], "{file}");
        let resolved =
            resolver.resolve(Path::new(file), Path::new(ROOT), &doc, &Mappings::default());
        assert_eq!(resolved.source, Some(SchemaSource::Catalogue));
        assert_eq!(resolved.uri.as_deref(), Some(expected));
        assert!(resolved.schema.is_some() && resolved.diagnostics.is_empty());
    }
    let resolved = resolver.resolve(
        Path::new("file.json"),
        Path::new(ROOT),
        &doc,
        &Mappings::default(),
    );
    assert!(
        resolved.source.is_none() && resolved.schema.is_none() && resolved.diagnostics.is_empty()
    );
}

#[test]
fn local_paths_use_their_source_base_and_file_uris_decode_spaces() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let configs = root.join("configs");
    fs::create_dir(&configs).unwrap();
    let document_schema = configs.join("my rules.json");
    fs::write(&document_schema, r#"{"type":"integer"}"#).unwrap();
    fs::write(root.join("my rules.json"), r#"{"type":"object"}"#).unwrap();
    let path = configs.join("package.json");
    let mut resolver = Resolver::new();
    let explicit = parse(r#"{"$schema":"./my rules.json"}"#, Mode::Json);
    let resolved = resolver.resolve(&path, root, &explicit, &Mappings::default());
    let local_id = resolved.schema.unwrap();
    assert_eq!(resolved.source, Some(SchemaSource::Document));
    assert!(resolved.diagnostics.is_empty());
    assert!(validate(resolver.schemas(), local_id, &parse("1", Mode::Json)).is_empty());
    assert_eq!(
        validate(resolver.schemas(), local_id, &explicit)[0].keyword,
        Some("type")
    );

    let file_uri = format!(
        "file://{}",
        document_schema.to_str().unwrap().replace(' ', "%20")
    );
    let doc = parse("{}", Mode::Json);
    let mut mappings = Mappings {
        project: vec![],
        user: vec![mapping("*.json", &file_uri)],
    };
    let resolved = resolver.resolve(&path, root, &doc, &mappings);
    assert_eq!(resolved.source, Some(SchemaSource::UserMapping));
    assert_eq!(resolved.schema, Some(local_id));
    assert!(resolved.diagnostics.is_empty());

    mappings.user[0].schema = "configs/my rules.json".into();
    let resolved = resolver.resolve(&path, root, &doc, &mappings);
    assert_eq!(resolved.source, Some(SchemaSource::UserMapping));
    assert!(resolved.schema.is_none());
    assert!(
        resolved.diagnostics[0]
            .message
            .contains("absolute schema path")
    );

    mappings.project.push(mapping("*.json", "my rules.json"));
    let resolved = resolver.resolve(&path, root, &doc, &mappings);
    assert_eq!(resolved.source, Some(SchemaSource::ProjectMapping));
    assert!(resolved.diagnostics.is_empty());
    assert!(validate(resolver.schemas(), resolved.schema.unwrap(), &doc).is_empty());
}

#[test]
fn local_schema_cache_reuses_ids_and_invalidates_on_mtime_and_size() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = Path::new("package.json");
    let schema_path = root.join("schema.json");
    let document = parse(r#"{"$schema":"./schema.json"}"#, Mode::Json);
    let mappings = Mappings::default();
    let mut resolver = Resolver::new();

    fs::write(&schema_path, r#"{"type":"object"}"#).unwrap();
    let first = resolver
        .resolve(path, root, &document, &mappings)
        .schema
        .unwrap();
    assert_eq!(
        resolver.resolve(path, root, &document, &mappings).schema,
        Some(first)
    );

    let stamp = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let mut file = fs::File::create(&schema_path).unwrap();
    use std::io::Write;
    file.write_all(br#"{"type":"string"}"#).unwrap();
    file.set_times(fs::FileTimes::new().set_modified(stamp))
        .unwrap();
    let second = resolver
        .resolve(path, root, &document, &mappings)
        .schema
        .unwrap();
    assert_ne!(first, second);
    assert_eq!(
        validate(resolver.schemas(), second, &document)[0].keyword,
        Some("type")
    );

    file.set_len(0).unwrap();
    use std::io::{Seek, SeekFrom};
    file.seek(SeekFrom::Start(0)).unwrap();
    file.write_all(b"true").unwrap();
    file.set_times(fs::FileTimes::new().set_modified(stamp))
        .unwrap();
    let third = resolver
        .resolve(path, root, &document, &mappings)
        .schema
        .unwrap();
    assert_ne!(third, second);

    fs::write(&schema_path, "{").unwrap();
    let invalid = resolver.resolve(path, root, &document, &mappings);
    assert!(invalid.schema.is_none());
    assert_eq!(invalid.diagnostics[0].severity, Severity::Warning);
    fs::remove_file(&schema_path).unwrap();
    let missing = resolver.resolve(path, root, &document, &mappings);
    assert!(missing.schema.is_none());
    assert_eq!(missing.diagnostics[0].severity, Severity::Warning);
}

#[test]
fn oversized_local_files_warn_at_the_schema_value() {
    let dir = tempfile::tempdir().unwrap();
    fs::File::create(dir.path().join("large.json"))
        .unwrap()
        .set_len(8 * 1024 * 1024 + 1)
        .unwrap();

    let source = r#"{"$schema":"large.json"}"#;
    let document = parse(source, Mode::Json);
    let result = Resolver::new().resolve(
        Path::new("package.json"),
        dir.path(),
        &document,
        &Mappings::default(),
    );
    assert!(result.schema.is_none());
    assert_eq!(result.diagnostics.len(), 1, "{result:?}");
    let warning = &result.diagnostics[0];
    assert_eq!(warning.severity, Severity::Warning);
    assert_eq!(&source[warning.range.clone()], r#""large.json""#);
    assert!(warning.message.contains("8 MiB"));
}

#[cfg(unix)]
#[test]
fn a_fifo_is_rejected_without_waiting_for_a_writer() {
    use std::{ffi::CString, os::unix::ffi::OsStrExt, sync::mpsc};

    let dir = tempfile::tempdir().unwrap();
    let path = CString::new(dir.path().join("pipe.json").as_os_str().as_bytes()).unwrap();
    // mkfifo copies the valid NUL-terminated path and the directory owns the pipe.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    let (send, receive) = mpsc::channel();
    let thread = std::thread::spawn(move || {
        let document = parse(r#"{"$schema":"pipe.json"}"#, Mode::Json);
        let result = Resolver::new().resolve(
            Path::new("package.json"),
            dir.path(),
            &document,
            &Mappings::default(),
        );
        send.send(result).unwrap();
    });
    let result = receive
        .recv_timeout(Duration::from_secs(10))
        .expect("a FIFO must never block schema resolution");
    thread.join().unwrap();
    assert!(result.schema.is_none());
    assert_eq!(result.diagnostics.len(), 1, "{result:?}");
    assert_eq!(result.diagnostics[0].severity, Severity::Warning);
    assert!(result.diagnostics[0].message.contains("not a regular file"));
}

#[test]
fn regression_schema_uri_userinfo_is_absent_from_public_output() {
    let uri = "https://user:FIXTURE-MARKER@x.invalid/s.json";
    let source = format!(r#"{{"$schema":"{uri}"}}"#);
    let mut resolver = Resolver::new();
    let resolved = resolver.resolve(
        Path::new("file.json"),
        Path::new(ROOT),
        &parse(&source, Mode::Json),
        &Mappings::default(),
    );
    let error = resolver.add_schema(uri, "{").unwrap_err();
    let compile_error = resolver.add_schema(uri, r#"{"type":42}"#).unwrap_err();
    let observed = format!("{resolved:?} {error} {error:?} {compile_error} {compile_error:?}");
    assert!(!observed.contains("FIXTURE-MARKER"), "{observed}");
    assert_eq!(resolved.uri.as_deref(), Some("https://x.invalid/s.json"));
}

#[test]
fn regression_local_schema_loads_sibling_reference() {
    assert_local_reference(|_| "parts.json".into(), r#"{"type":"integer"}"#);
}

#[test]
fn regression_local_schema_loads_file_uri_with_fragment() {
    assert_local_reference(
        |path| format!("file://{}#/$defs/part", path.display()),
        r#"{"$defs":{"part":{"type":"integer"}}}"#,
    );
}

#[test]
fn regression_local_schema_loads_authority_free_file_uri() {
    assert_local_reference(
        |path| format!("file:{}#/$defs/part", path.display()),
        r#"{"$defs":{"part":{"type":"integer"}}}"#,
    );
}

fn assert_local_reference(reference: impl FnOnce(&Path) -> String, part: &str) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let parts = root.join("parts.json");
    fs::write(&parts, part).unwrap();
    fs::write(
        root.join("schema.json"),
        format!(r#"{{"$ref":"{}"}}"#, reference(&parts)),
    )
    .unwrap();
    let document = parse(r#"{"$schema":"schema.json"}"#, Mode::Json);
    let mut resolver = Resolver::new();
    let resolved = resolver.resolve(
        Path::new("file.json"),
        root,
        &document,
        &Mappings::default(),
    );
    assert!(resolved.diagnostics.is_empty(), "{resolved:?}");
    let diagnostics = validate(resolver.schemas(), resolved.schema.unwrap(), &document);
    assert_eq!(
        diagnostics.first().and_then(|d| d.keyword),
        Some("type"),
        "{diagnostics:?}"
    );
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
}

#[test]
fn regression_unresolved_schema_reference_is_reported_once_and_sanitized() {
    let dir = tempfile::tempdir().unwrap();
    let reference = r#"{"$ref":"https://user:FIXTURE-MARKER@x.invalid/missing.json"}"#;
    fs::write(
        dir.path().join("schema.json"),
        format!(r#"{{"allOf":[{reference},{reference}]}}"#),
    )
    .unwrap();
    let document = parse(r#"{"$schema":"schema.json"}"#, Mode::Json);
    let mut resolver = Resolver::new();
    let resolved = resolver.resolve(
        Path::new("file.json"),
        dir.path(),
        &document,
        &Mappings::default(),
    );
    let diagnostics = validate(resolver.schemas(), resolved.schema.unwrap(), &document);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].severity, Severity::Info);
    assert!(
        diagnostics[0]
            .message
            .contains("https://x.invalid/missing.json")
    );
    assert!(!diagnostics[0].message.contains("FIXTURE-MARKER"));
}

#[test]
fn local_references_refresh_transitive_files_and_drop_stale_rules() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("schema.json"), r#"{"$ref":"parts.json"}"#).unwrap();
    fs::write(root.join("parts.json"), r#"{"$ref":"rule.json"}"#).unwrap();
    let rule = root.join("rule.json");
    fs::write(&rule, r#"{"type":"integer"}"#).unwrap();
    let document = parse(r#"{"$schema":"schema.json"}"#, Mode::Json);
    let mut resolver = Resolver::new();
    let mut diagnostics = || {
        let resolved = resolver.resolve(
            Path::new("file.json"),
            root,
            &document,
            &Mappings::default(),
        );
        validate(resolver.schemas(), resolved.schema.unwrap(), &document)
    };
    assert_eq!(diagnostics()[0].keyword, Some("type"));
    fs::write(&rule, r#"{"type":"object"}"#).unwrap();
    assert!(diagnostics().is_empty());
    fs::remove_file(rule).unwrap();
    let missing = diagnostics();
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].severity, Severity::Info);
    assert!(missing[0].message.ends_with("/rule.json"));
}

#[test]
fn local_reference_loading_stops_at_the_file_limit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for file in 0..33 {
        fs::write(
            root.join(format!("{file}.json")),
            format!(r#"{{"$ref":"{}.json"}}"#, file + 1),
        )
        .unwrap();
    }
    fs::write(root.join("33.json"), r#"{"type":"integer"}"#).unwrap();
    let document = parse(r#"{"$schema":"0.json"}"#, Mode::Json);
    let mut resolver = Resolver::new();
    let resolved = resolver.resolve(
        Path::new("file.json"),
        root,
        &document,
        &Mappings::default(),
    );
    let diagnostics = validate(resolver.schemas(), resolved.schema.unwrap(), &document);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].severity, Severity::Info);
    assert!(diagnostics[0].message.ends_with("/33.json"));
}

#[test]
fn a_vscode_pattern_matches_only_inside_the_vscode_directory() {
    let mut resolver = Resolver::new();
    let document = parse("{}", Mode::Jsonc);
    for (path, uri) in [
        (".vscode/launch.json", Some(VSCODE_LAUNCH)),
        ("/project/.vscode/launch.json", Some(VSCODE_LAUNCH)),
        ("/other/.vscode/launch.json", None),
        ("launch.json", None),
        (".vscode/settings.json", None),
        (".vscode/other/launch.json", None),
    ] {
        let result = resolver.resolve(
            Path::new(path),
            Path::new(ROOT),
            &document,
            &Mappings::default(),
        );
        assert_eq!(result.uri.as_deref(), uri, "{path}");
        assert_eq!(result.schema.is_some(), uri.is_some(), "{path}");
        assert!(result.diagnostics.is_empty(), "{result:?}");
    }
}

#[test]
fn a_bundled_target_resolves_from_every_tier() {
    let mut resolver = Resolver::new();
    let path = Path::new(".vscode/launch.json");
    let root = Path::new(ROOT);
    let plain = parse("{}", Mode::Jsonc);
    let explicit = parse(r#"{"$schema":"vscode://schemas/launch"}"#, Mode::Jsonc);
    let target = mapping("launch.json", VSCODE_LAUNCH);
    let catalogue = resolver.resolve(path, root, &plain, &Mappings::default());
    let id = catalogue.schema.expect("launch catalogue schema");
    for (document, mappings, source) in [
        (&plain, Mappings::default(), SchemaSource::Catalogue),
        (&explicit, Mappings::default(), SchemaSource::Document),
        (
            &plain,
            Mappings {
                project: vec![target.clone()],
                user: vec![],
            },
            SchemaSource::ProjectMapping,
        ),
        (
            &plain,
            Mappings {
                project: vec![],
                user: vec![target],
            },
            SchemaSource::UserMapping,
        ),
    ] {
        let result = resolver.resolve(path, root, document, &mappings);
        assert_eq!(result.source, Some(source));
        assert_eq!(result.schema, Some(id));
        assert!(result.diagnostics.is_empty(), "{result:?}");
    }
}

#[test]
fn restricted_document_schemas_refuse_local_targets_outside_the_root() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("project");
    fs::create_dir(&root).unwrap();
    let outside = directory.path().join("outside.json");
    fs::write(&outside, r#"{"type":"number"}"#).unwrap();
    fs::write(root.join("inside.json"), "{}").unwrap();
    fs::write(
        root.join("schema.json"),
        r#"{"allOf":[{"$ref":"inside.json"},{"$ref":"../outside.json"}]}"#,
    )
    .unwrap();
    let mut resolver = Resolver::new();
    resolver.restrict_document_schemas(Some(root.clone()));
    let path = Path::new("file.json");
    let mappings = Mappings {
        user: vec![mapping("file.json", outside.to_str().unwrap())],
        ..Mappings::default()
    };
    let resolve = |resolver: &mut Resolver, source: &str| {
        resolver.resolve(path, &root, &parse(source, Mode::Json), &mappings)
    };
    assert!(resolve(&mut resolver, "{}").schema.is_some());

    let mut refused_paths = vec!["../outside.json"];
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, root.join("link.json")).unwrap();
        refused_paths.push("link.json");
    }
    for target in refused_paths {
        let source = format!(r#"{{"$schema":"{target}"}}"#);
        let result = resolve(&mut resolver, &source);
        assert_eq!(result.source, Some(SchemaSource::Document));
        assert!(result.schema.is_none(), "{result:?}");
        assert_eq!(result.diagnostics.len(), 1, "{result:?}");
        assert_eq!(result.diagnostics[0].severity, Severity::Warning);
        assert_eq!(
            &source[result.diagnostics[0].range.clone()],
            format!("\"{target}\"")
        );
        assert!(result.diagnostics[0].message.contains("outside"));
    }

    let source = r#"{"$schema":"schema.json"}"#;
    let result = resolve(&mut resolver, source);
    let schema = result.schema.expect("in-project root schema");
    assert_eq!(result.diagnostics.len(), 1, "{result:?}");
    assert_eq!(result.diagnostics[0].severity, Severity::Warning);
    assert!(result.diagnostics[0].message.contains("outside.json"));
    let diagnostics = validate(resolver.schemas(), schema, &parse(source, Mode::Json));
    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| diagnostic.severity != Severity::Error),
        "{diagnostics:?}"
    );
    assert_eq!(
        diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.message.contains("schema reference"))
            .count(),
        1,
        "{diagnostics:?}"
    );

    resolver.restrict_document_schemas(None);
    assert!(
        resolve(&mut resolver, r#"{"$schema":"../outside.json"}"#)
            .schema
            .is_some()
    );
}
