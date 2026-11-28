use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use sha2::{Digest, Sha256};
use tempest_json::{Draft, Mode, SchemaSet, bundled, bundled_by_name, bundled_for_uri, parse};

const ALLOWED_UNBUNDLED: &[&str] = &[
    "https://json.schemastore.org/ava.json",
    "https://json.schemastore.org/jscpd.json",
    "https://json.schemastore.org/madge.json",
    "https://json.schemastore.org/nodemon.json",
    "https://json.schemastore.org/semantic-release.json",
    "https://json.schemastore.org/stylelintrc.json",
    "https://www.schemastore.org/quikrun.json",
];

#[test]
fn bundled_bytes_match_the_provenance_and_cover_every_schema_file() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas");
    let mut expected = provenance(&root);
    let license_file = root.join("../../../docs/licenses/Apache-2.0.md");
    let license_and_notice = fs::read_to_string(license_file).unwrap();
    let (license, notice) = license_and_notice
        .split_once("\n## SchemaStore NOTICE\n\n")
        .unwrap();
    for (name, text) in [
        ("Apache-2.0.md#license", license),
        ("Apache-2.0.md#schemastore-notice", notice),
    ] {
        assert_hash(name, text.as_bytes(), &expected.remove(name).unwrap());
    }

    assert_eq!(
        names_in(&root),
        expected
            .keys()
            .cloned()
            .chain(["PROVENANCE.md".into()])
            .collect()
    );
    for schema in bundled() {
        let basename = schema.uri.rsplit_once('/').unwrap().1;
        let name = if basename.ends_with(".json") {
            basename.into()
        } else {
            format!("{basename}.json")
        };
        let hash = expected
            .remove(&name)
            .unwrap_or_else(|| panic!("missing provenance for {name}"));
        assert_hash(&name, schema.text.as_bytes(), &hash);
    }
    assert!(
        expected.is_empty(),
        "schema files absent from bundle: {expected:?}"
    );
}

#[test]
fn official_test_data_bytes_match_the_provenance() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/suite");
    let expected = provenance(&root);
    let mut names = names_in(&root);
    assert!(names.remove("PROVENANCE.md"));
    assert!(names.remove("validation"));
    names.extend(
        names_in(&root.join("validation"))
            .into_iter()
            .map(|name| format!("validation/{name}")),
    );
    assert_eq!(names, expected.keys().cloned().collect());
    for (name, hash) in expected {
        assert_hash(&name, &fs::read(root.join(&name)).unwrap(), &hash);
    }
}

#[test]
fn bundle_compiles_with_exact_ids_and_external_reference_allowlist() {
    let mut set = SchemaSet::new();
    for schema in bundled() {
        let document = parse(schema.text, Mode::Json);
        let id = document
            .root()
            .unwrap()
            .get("$id")
            .unwrap()
            .value()
            .string()
            .unwrap();
        assert_eq!(schema.uri, id.as_ref());
        let id = set.add(schema.uri, schema.text).unwrap();
        assert_eq!(set.draft(id), Draft::Draft7);
    }
    let mut unbundled = BTreeSet::new();
    let eslint = bundled_for_uri("https://www.schemastore.org/eslintrc").unwrap();
    let plugins =
        bundled_for_uri("https://json.schemastore.org/partial-eslint-plugins.json").unwrap();
    assert!(plugins.file_patterns.is_empty());
    assert!(
        set.external_refs(eslint.uri)
            .contains(&plugins.uri.to_owned())
    );
    assert_eq!(
        set.lookup(plugins.uri).map(|id| set.draft(id)),
        Some(Draft::Draft7)
    );
    for schema in bundled() {
        for reference in set.external_refs(schema.uri) {
            if bundled_for_uri(&reference).is_some() {
                assert!(
                    set.lookup(&reference).is_some(),
                    "{} misses {reference}",
                    schema.uri
                );
            } else {
                unbundled.insert(reference);
            }
        }
    }
    assert_eq!(
        unbundled.iter().map(String::as_str).collect::<Vec<_>>(),
        ALLOWED_UNBUNDLED
    );
}

#[test]
fn schema_store_aliases_cover_both_hosts_schemes_and_suffixes() {
    let canonical = "https://json.schemastore.org/tsconfig";
    for scheme in ["http", "https"] {
        for host in ["www.schemastore.org", "json.schemastore.org"] {
            for suffix in ["", ".json", "#", ".json#"] {
                let alias = format!("{scheme}://{host}/tsconfig{suffix}");
                assert_eq!(bundled_for_uri(&alias).unwrap().uri, canonical, "{alias}");
            }
        }
    }
    for unrelated in [
        "https://example.org/tsconfig.json",
        "https://json.schemastore.org/tsconfig.json#/anything",
        "https://example.schemastore.org/tsconfig.json",
        "https://json.schemastore.org/missing.json",
    ] {
        assert!(bundled_for_uri(unrelated).is_none(), "{unrelated}");
    }
}

#[test]
fn vendor_alias_uris_resolve_to_their_bundled_schema() {
    for (name, alias, uri) in [
        (
            "tsconfig",
            "http://json.schemastore.org/tsconfig",
            "https://json.schemastore.org/tsconfig",
        ),
        (
            "package",
            "https://www.schemastore.org/package",
            "https://json.schemastore.org/package.json",
        ),
        (
            "jsconfig",
            "https://www.schemastore.org/jsconfig",
            "https://json.schemastore.org/jsconfig.json",
        ),
        (
            "prettierrc",
            "http://json.schemastore.org/prettierrc",
            "https://www.schemastore.org/prettierrc.json",
        ),
        (
            "babelrc",
            "https://www.schemastore.org/babelrc",
            "https://json.schemastore.org/babelrc.json",
        ),
        (
            "vscode-launch",
            "vscode://schemas/launch",
            "tempest://schemas/vscode-launch.json",
        ),
        (
            "vscode-tasks",
            "vscode://schemas/tasks",
            "tempest://schemas/vscode-tasks.json",
        ),
    ] {
        let by_uri = bundled_for_uri(uri).unwrap();
        assert_eq!(by_uri.name, name);
        assert!(by_uri.aliases.contains(&alias), "{alias}");
        assert!(std::ptr::eq(bundled_for_uri(alias).unwrap(), by_uri));
        assert!(std::ptr::eq(
            bundled_for_uri(&format!("{alias}#")).unwrap(),
            by_uri
        ));
        assert!(bundled_for_uri(&format!("{alias}#/properties")).is_none());
    }
    assert!(bundled_for_uri("https://json.schemastore.org/vscode-launch.json").is_none());
}

#[test]
fn bundled_by_name_accepts_short_names_with_and_without_json() {
    for name in ["package", "tsconfig", "babelrc", "vscode-extensions"] {
        let schema = bundled_by_name(name).unwrap();
        assert_eq!(schema.name, name);
        assert!(std::ptr::eq(
            bundled_by_name(&format!("{name}.json")).unwrap(),
            schema
        ));
        assert!(std::ptr::eq(bundled_for_uri(schema.uri).unwrap(), schema));
        assert!(bundled_for_uri(name).is_none());
        assert!(bundled_by_name(schema.uri).is_none());
    }
    assert!(bundled_by_name("missing").is_none());
}

fn provenance(root: &Path) -> BTreeMap<String, String> {
    let text = fs::read_to_string(root.join("PROVENANCE.md")).unwrap();
    let mut entries = BTreeMap::new();
    for line in text.lines().filter(|line| line.starts_with("| `")) {
        let columns: Vec<_> = line
            .split('|')
            .map(|column| column.trim().trim_matches('`'))
            .collect();
        assert_eq!(columns.len(), 7, "{line}");
        assert!(
            entries
                .insert(columns[1].to_owned(), columns[4].to_owned())
                .is_none(),
            "duplicate provenance row: {line}"
        );
    }
    assert!(!entries.is_empty());
    entries
}

fn names_in(root: &Path) -> BTreeSet<String> {
    fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

fn assert_hash(name: &str, bytes: &[u8], expected: &str) {
    assert_eq!(
        format!("{:x}", Sha256::digest(bytes)),
        expected,
        "SHA-256 of {name}"
    );
}
