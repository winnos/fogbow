use std::{
    fs,
    path::Path,
    time::{Duration, SystemTime},
};

use tempest_json::{Mapping, Mappings, Mode, Resolver, SchemaSource, Severity, parse, validate};

const CUSTOM: &str = "https://tempest.test/schema.json";
const PACKAGE: &str = "https://json.schemastore.org/package.json";
const CONFIG: &str = "https://json.schemastore.org/tsconfig";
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
    ] {
        let bundle_matches: Vec<_> = tempest_json::bundled()
            .iter()
            .filter(|schema| {
                schema
                    .file_patterns
                    .iter()
                    .any(|pattern| Glob::new(pattern).unwrap().compile_matcher().is_match(file))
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
