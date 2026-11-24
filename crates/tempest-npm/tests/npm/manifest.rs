use std::fs;

use tempest_npm::{HintError, Section};

use super::Fixture;

#[test]
fn all_four_dependency_sections_are_read() {
    let fixture = Fixture::new();
    let manifest = fixture.manifest(
        "package.json",
        r#"{
            "optionalDependencies": {"optional": "^1", "another-optional": "^2"},
            "devDependencies": {"dev": "^3"},
            "dependencies": {"runtime": "^4"},
            "peerDependencies": {"peer": "^5"}
        }"#,
    );
    let hints = fixture.hints(&manifest).unwrap();
    let sections = hints
        .iter()
        .map(|hint| (hint.name.as_str(), hint.section))
        .collect::<Vec<_>>();
    assert_eq!(
        sections,
        [
            ("optional", Section::OptionalDependencies),
            ("another-optional", Section::OptionalDependencies),
            ("dev", Section::DevDependencies),
            ("runtime", Section::Dependencies),
            ("peer", Section::PeerDependencies),
        ]
    );
}

#[test]
fn declared_range_points_at_the_version_string() {
    let fixture = Fixture::new();
    let source = "\u{feff}{\"name\":\"dépôt\", \"dependencies\":{\"pkg\":\"^1\\u002e2.3\"}}";
    let manifest = fixture.manifest("package.json", source);
    let hints = fixture.hints(&manifest).unwrap();
    assert_eq!(hints[0].declared, "^1.2.3");
    assert_eq!(&source[hints[0].declared_range.clone()], r"^1\u002e2.3");
}

#[test]
fn manifest_with_a_syntax_error_reports_line_and_column() {
    let fixture = Fixture::new();
    let manifest = fixture.manifest("package.json", "{\n  \"dependencies\": }\n");
    let Err(HintError::Manifest(error)) = fixture.hints(&manifest) else {
        panic!("Expected a manifest syntax error");
    };
    assert!(error.file.ends_with("/project/package.json"));
    assert_eq!((error.line, error.column), (2, 19));
}

#[test]
fn manifest_outside_the_project_is_refused() {
    let fixture = Fixture::new();
    let manifest = fixture.manifest("../package.json", "{}");
    assert!(matches!(
        fixture.hints(&manifest),
        Err(HintError::OutsideProject)
    ));

    #[cfg(unix)]
    {
        let link = fixture.root.join("package.json");
        std::os::unix::fs::symlink(manifest, &link).unwrap();
        assert!(matches!(
            fixture.hints(&link),
            Err(HintError::OutsideProject)
        ));
    }
}

#[test]
fn oversized_manifest_is_refused() {
    let fixture = Fixture::new();
    let manifest = fixture.manifest("package.json", "{}");
    fs::OpenOptions::new()
        .write(true)
        .open(&manifest)
        .unwrap()
        .set_len(1024 * 1024 + 1)
        .unwrap();
    let Err(HintError::Io(error)) = fixture.hints(&manifest) else {
        panic!("Expected the manifest size guard to reject the file");
    };
    assert!(error.to_string().contains("exceeds 1 MiB"));
}
