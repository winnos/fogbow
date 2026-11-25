/// An embedded SchemaStore schema and the filename globs that select it.
#[derive(Debug)]
pub struct BundledSchema {
    pub uri: &'static str,
    pub file_patterns: &'static [&'static str],
    pub text: &'static str,
}

const SCHEMAS: &[BundledSchema] = &[
    BundledSchema {
        uri: "https://json.schemastore.org/package.json",
        file_patterns: &["package.json"],
        text: include_str!("../schemas/package.json"),
    },
    BundledSchema {
        uri: "https://json.schemastore.org/tsconfig",
        file_patterns: &["tsconfig.json", "tsconfig.*.json"],
        text: include_str!("../schemas/tsconfig.json"),
    },
    BundledSchema {
        uri: "https://json.schemastore.org/jsconfig.json",
        file_patterns: &["jsconfig.json"],
        text: include_str!("../schemas/jsconfig.json"),
    },
    BundledSchema {
        uri: "https://json.schemastore.org/eslintrc.json",
        file_patterns: &[".eslintrc", ".eslintrc.json"],
        text: include_str!("../schemas/eslintrc.json"),
    },
    BundledSchema {
        uri: "https://www.schemastore.org/prettierrc.json",
        file_patterns: &[".prettierrc", ".prettierrc.json"],
        text: include_str!("../schemas/prettierrc.json"),
    },
    BundledSchema {
        uri: "https://json.schemastore.org/partial-eslint-plugins.json",
        file_patterns: &[],
        text: include_str!("../schemas/partial-eslint-plugins.json"),
    },
];

pub fn bundled() -> &'static [BundledSchema] {
    SCHEMAS
}

/// Accepts either SchemaStore host and scheme, with an optional `.json`
/// suffix and an optional empty fragment.
pub fn bundled_for_uri(uri: &str) -> Option<&'static BundledSchema> {
    let name = schema_name(uri)?;
    SCHEMAS
        .iter()
        .find(|schema| schema_name(schema.uri) == Some(name))
}

fn schema_name(uri: &str) -> Option<&str> {
    let uri = uri
        .strip_prefix("https://")
        .or_else(|| uri.strip_prefix("http://"))?;
    let (host, name) = uri.split_once('/')?;
    if !matches!(host, "json.schemastore.org" | "www.schemastore.org") {
        return None;
    }
    let name = name.strip_suffix('#').unwrap_or(name);
    Some(name.strip_suffix(".json").unwrap_or(name))
}
