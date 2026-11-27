/// An embedded schema and the document path globs that select it.
#[derive(Debug)]
pub struct BundledSchema {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub uri: &'static str,
    pub file_patterns: &'static [&'static str],
    pub text: &'static str,
}

const SCHEMAS: &[BundledSchema] = &[
    BundledSchema {
        name: "package",
        aliases: &["https://www.schemastore.org/package"],
        uri: "https://json.schemastore.org/package.json",
        file_patterns: &["package.json"],
        text: include_str!("../schemas/package.json"),
    },
    BundledSchema {
        name: "tsconfig",
        aliases: &[
            "http://json.schemastore.org/tsconfig",
            "https://www.schemastore.org/tsconfig",
        ],
        uri: "https://json.schemastore.org/tsconfig",
        file_patterns: &["tsconfig.json", "tsconfig.*.json"],
        text: include_str!("../schemas/tsconfig.json"),
    },
    BundledSchema {
        name: "jsconfig",
        aliases: &["https://www.schemastore.org/jsconfig"],
        uri: "https://json.schemastore.org/jsconfig.json",
        file_patterns: &["jsconfig.json"],
        text: include_str!("../schemas/jsconfig.json"),
    },
    BundledSchema {
        name: "eslintrc",
        aliases: &[],
        uri: "https://json.schemastore.org/eslintrc.json",
        file_patterns: &[".eslintrc", ".eslintrc.json"],
        text: include_str!("../schemas/eslintrc.json"),
    },
    BundledSchema {
        name: "prettierrc",
        aliases: &["http://json.schemastore.org/prettierrc"],
        uri: "https://www.schemastore.org/prettierrc.json",
        file_patterns: &[".prettierrc", ".prettierrc.json"],
        text: include_str!("../schemas/prettierrc.json"),
    },
    BundledSchema {
        name: "partial-eslint-plugins",
        aliases: &[],
        uri: "https://json.schemastore.org/partial-eslint-plugins.json",
        file_patterns: &[],
        text: include_str!("../schemas/partial-eslint-plugins.json"),
    },
];

pub fn bundled() -> &'static [BundledSchema] {
    SCHEMAS
}

/// Accepts a catalogue short name with or without the `.json` suffix.
pub fn bundled_by_name(name: &str) -> Option<&'static BundledSchema> {
    let name = name.strip_suffix(".json").unwrap_or(name);
    SCHEMAS.iter().find(|schema| schema.name == name)
}

/// Matches bundled IDs and registered aliases, allowing an empty fragment.
/// SchemaStore IDs also accept either host, scheme and `.json` suffix.
pub fn bundled_for_uri(uri: &str) -> Option<&'static BundledSchema> {
    let uri = uri.strip_suffix('#').unwrap_or(uri);
    if let Some(schema) = SCHEMAS
        .iter()
        .find(|schema| schema.uri == uri || schema.aliases.contains(&uri))
    {
        return Some(schema);
    }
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
    Some(name.strip_suffix(".json").unwrap_or(name))
}
