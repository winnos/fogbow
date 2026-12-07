use std::borrow::Cow;

pub(crate) const SCHEMA_PREFIX: &str = "fogbow://schemas/";
const LEGACY_SCHEMA_PREFIX: &str = "tempest://schemas/";

/// Normalize first-party schema URIs saved by older versions.
pub fn canonical_schema_uri(uri: &str) -> Cow<'_, str> {
    match uri.strip_prefix(LEGACY_SCHEMA_PREFIX) {
        Some(suffix) => Cow::Owned(format!("{SCHEMA_PREFIX}{suffix}")),
        None => Cow::Borrowed(uri),
    }
}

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
    BundledSchema {
        name: "babelrc",
        aliases: &["https://www.schemastore.org/babelrc"],
        uri: "https://json.schemastore.org/babelrc.json",
        file_patterns: &[".babelrc", ".babelrc.json", "babel.config.json"],
        text: include_str!("../schemas/babelrc.json"),
    },
    BundledSchema {
        name: "vscode-launch",
        aliases: &["vscode://schemas/launch"],
        uri: "fogbow://schemas/vscode-launch.json",
        file_patterns: &[".vscode/launch.json"],
        text: include_str!("../schemas/vscode-launch.json"),
    },
    BundledSchema {
        name: "vscode-tasks",
        aliases: &["vscode://schemas/tasks"],
        uri: "fogbow://schemas/vscode-tasks.json",
        file_patterns: &[".vscode/tasks.json"],
        text: include_str!("../schemas/vscode-tasks.json"),
    },
    BundledSchema {
        name: "vscode-extensions",
        aliases: &[],
        uri: "fogbow://schemas/vscode-extensions.json",
        file_patterns: &[".vscode/extensions.json"],
        text: include_str!("../schemas/vscode-extensions.json"),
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
    let canonical = canonical_schema_uri(uri);
    let uri = canonical.strip_suffix('#').unwrap_or(&canonical);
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
