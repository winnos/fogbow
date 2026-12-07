//! Toolkit-independent JSON validation requests and results.
use super::{
    diagnostics::{Diagnostic, Severity},
    lsp::{
        Additional, CompletionAnswer, HoverAnswer, ItemAnswer, ItemPayload, ItemRanges, MainEdit,
    },
    settings::SchemaMappings,
};
use fogbow_json::{Mapping, Mappings, Mode, Resolved, Resolver, SchemaId, SchemaSet, SchemaSource};
use fogbow_lsp::{
    hover::{Markup, MarkupKind},
    lifecycle::ServerId,
};
use fogbow_syntax::{
    CommentConfigPaths, JsonDialect, json_dialect, json_needs_probe, looks_like_json,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

pub const JSON_SERVER: ServerId = ServerId(u64::MAX - 1);
pub const SCHEMA_SIZE_LIMIT: usize = 2 * 1024 * 1024;
pub const DIAGNOSTIC_LIMIT: usize = 1_000;
// Local requests use the same ticket checks without a connection generation.
pub(crate) const JSON_GENERATION: u64 = 0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SchemaStatus {
    None,
    Resolved {
        name: String,
        uri: String,
        source: SchemaSource,
    },
    Offline {
        name: String,
        uri: String,
    },
    TooLarge {
        name: String,
        uri: String,
    },
}

impl SchemaStatus {
    pub fn label(&self) -> String {
        match self {
            Self::None => "No schema".into(),
            Self::Resolved { name, .. } => name.clone(),
            Self::Offline { name, .. } => format!("{name} (offline)"),
            Self::TooLarge { name, .. } => format!("{name} (too large)"),
        }
    }

    pub fn tooltip(&self) -> Option<String> {
        match self {
            Self::None => None,
            Self::Resolved { uri, source, .. } => {
                let origin = match source {
                    SchemaSource::Document => "from $schema",
                    SchemaSource::ProjectMapping | SchemaSource::UserMapping => {
                        "from settings: json.schemas"
                    }
                    SchemaSource::Catalogue if config_schemas::name(uri).is_some() => "from Fogbow",
                    SchemaSource::Catalogue => "bundled",
                };
                Some(format!("{uri}\n{origin}"))
            }
            Self::Offline { uri, .. } => Some(format!("Schema not available offline: {uri}")),
            Self::TooLarge { uri, .. } => Some(format!("{uri}\nFile is too large to validate.")),
        }
    }

    fn from_resolution(resolved: &Resolved) -> Self {
        let (Some(uri), Some(source)) = (&resolved.uri, resolved.source) else {
            return Self::None;
        };
        if resolved.schema.is_some() {
            Self::Resolved {
                name: schema_name(uri),
                uri: uri.clone(),
                source,
            }
        } else if resolved
            .diagnostics
            .iter()
            .any(|entry| entry.severity == fogbow_json::Severity::Info)
        {
            Self::Offline {
                name: schema_name(uri),
                uri: uri.clone(),
            }
        } else {
            Self::None
        }
    }
}

fn schema_name(uri: &str) -> String {
    if let Some(name) = config_schemas::name(uri) {
        return name.into();
    }
    if let Some(schema) = fogbow_json::bundled_for_uri(uri) {
        return schema.name.into();
    }
    let path = uri
        .split(['?', '#'])
        .next()
        .unwrap_or(uri)
        .trim_end_matches('/');
    Path::new(path)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("Schema")
        .into()
}

#[derive(Default)]
pub(crate) struct Configuration {
    pub revision: u64,
    pub mappings: Mappings,
    pub config_directory: Option<PathBuf>,
}

impl Configuration {
    pub(crate) fn updated(
        &self,
        mappings: &SchemaMappings,
        directory: Option<&Path>,
    ) -> Option<Self> {
        if self.config_directory.as_deref() == directory
            && self
                .mappings
                .user
                .iter()
                .map(|entry| (&entry.pattern, &entry.schema))
                .eq(mappings.0.iter().map(|(glob, target)| (glob, target)))
        {
            return None;
        }
        Some(Self {
            revision: self.revision + 1,
            mappings: user_mappings(mappings),
            config_directory: directory.map(Path::to_owned),
        })
    }
}

#[derive(Default)]
pub(crate) struct Worker {
    resolver: Resolver,
    restriction: Option<PathBuf>,
}

pub(crate) struct Request {
    pub root: PathBuf,
    pub path: PathBuf,
    pub dialect: JsonDialect,
    pub trusted: bool,
    pub configuration: Arc<Configuration>,
}

#[derive(Clone)]
pub(crate) struct SchemaSnapshot {
    pub(crate) id: SchemaId,
    pub(crate) set: Arc<SchemaSet>,
    document_schema: Option<Arc<str>>,
}

impl SchemaSnapshot {
    fn matches_document(&self, document: &fogbow_json::Document<'_>) -> bool {
        let reference = fogbow_json::document_schema_reference(document);
        reference.as_ref().map(|(uri, _)| uri.as_ref()) == self.document_schema.as_deref()
    }
}

pub(crate) struct SchemaQuery {
    pub text: fogbow_text::Buffer,
    pub dialect: JsonDialect,
    pub schema: SchemaSnapshot,
}

impl SchemaQuery {
    pub fn complete(self, offset: usize, version: u64) -> CompletionAnswer {
        let source = self.text.to_string();
        let document = fogbow_json::parse(&source, parse_mode(self.dialect));
        let mut items = if self.schema.matches_document(&document) {
            fogbow_json::complete(&self.schema.set, self.schema.id, &document, offset)
        } else {
            Vec::new()
        };
        let truncated = items.len() > CompletionAnswer::LIMIT;
        items.truncate(CompletionAnswer::LIMIT);
        let raw = Arc::new(serde_json::Value::Null);
        CompletionAnswer {
            version,
            items: items
                .into_iter()
                .map(|item| ItemAnswer {
                    payload: ItemPayload {
                        filter_text: item.label.clone(),
                        label: item.label,
                        label_detail: None,
                        label_description: None,
                        kind: match item.kind {
                            fogbow_json::CompletionKind::Property => 10,
                            fogbow_json::CompletionKind::Value => 12,
                        },
                        detail: None,
                        documentation: item.documentation.map(|documentation| Markup {
                            kind: if documentation.markdown {
                                MarkupKind::Markdown
                            } else {
                                MarkupKind::PlainText
                            },
                            text: documentation.text,
                        }),
                        deprecated: item.deprecated,
                        preselect: false,
                        sort_text: None,
                        insert: item.insert_text,
                        snippet: false,
                        edit_text: None,
                        raw: Arc::clone(&raw),
                    },
                    ranges: ItemRanges {
                        version,
                        main: MainEdit::Range(item.replace),
                        additional: Additional::Valid(Vec::new()),
                    },
                })
                .collect(),
            incomplete: false,
            truncated,
        }
    }

    pub fn hover(self, offset: usize) -> Option<HoverAnswer> {
        let source = self.text.to_string();
        let document = fogbow_json::parse(&source, parse_mode(self.dialect));
        if !self.schema.matches_document(&document) {
            return None;
        }
        let hover = fogbow_json::hover(&self.schema.set, self.schema.id, &document, offset)?;
        Some(HoverAnswer {
            contents: vec![Markup {
                kind: MarkupKind::Markdown,
                text: hover.markdown,
            }],
            range: Some(hover.range),
        })
    }
}

fn parse_mode(dialect: JsonDialect) -> Mode {
    match dialect {
        JsonDialect::Json => Mode::Json,
        JsonDialect::Jsonc => Mode::Jsonc,
        JsonDialect::Json5 => Mode::Json5,
    }
}

pub(crate) struct Validation {
    pub diagnostics: Vec<Diagnostic>,
    pub status: Option<SchemaStatus>,
    pub schema: Option<SchemaSnapshot>,
}

pub(crate) fn dialect(path: &Path, configs: Option<&CommentConfigPaths>) -> Option<JsonDialect> {
    json_dialect(path, configs)
}

impl Request {
    pub(crate) fn validate(self, worker: &Mutex<Worker>, text: &str) -> Validation {
        let config_schema = self
            .configuration
            .config_directory
            .as_deref()
            .filter(|_| self.dialect == JsonDialect::Jsonc)
            .and_then(|directory| config_schemas::for_path(directory, &self.path));
        if config_schema.is_none() && json_needs_probe(&self.path) && !looks_like_json(text) {
            return Validation {
                diagnostics: Vec::new(),
                status: None,
                schema: None,
            };
        }
        let document = fogbow_json::parse(text, parse_mode(self.dialect));
        let mut diagnostics: Vec<_> = document
            .diagnostics()
            .iter()
            .take(DIAGNOSTIC_LIMIT)
            .cloned()
            .map(ui_diagnostic)
            .collect();
        let mut status = SchemaStatus::None;
        let mut schema = None;
        if text.len() <= SCHEMA_SIZE_LIMIT {
            let resolved = {
                let mut worker = worker.lock().unwrap();
                let restriction = (!self.trusted).then(|| self.root.clone());
                if worker.restriction != restriction {
                    if restriction.is_some() {
                        // Compiled schemas may include local resources loaded before trust changed.
                        worker.resolver = Resolver::new();
                    }
                    worker
                        .resolver
                        .restrict_document_schemas(restriction.clone());
                    worker.restriction = restriction;
                }
                if let Some((uri, _)) = Resolver::schema_association(
                    &self.path,
                    &self.root,
                    &document,
                    &self.configuration.mappings,
                ) && let Some(config) = config_schemas::for_uri(&uri)
                {
                    config.register(&mut worker.resolver);
                }
                let mut resolved = worker.resolver.resolve(
                    &self.path,
                    &self.root,
                    &document,
                    &self.configuration.mappings,
                );
                if let Some(config) = config_schema
                    && matches!(resolved.source, None | Some(SchemaSource::Catalogue))
                {
                    resolved.schema = Some(config.register(&mut worker.resolver));
                    resolved.source = Some(SchemaSource::Catalogue);
                    resolved.uri = Some(config.uri().into());
                }
                schema = resolved.schema.map(|id| SchemaSnapshot {
                    id,
                    set: Arc::new(worker.resolver.schemas().snapshot()),
                    document_schema: fogbow_json::document_schema_reference(&document)
                        .map(|(uri, _)| Arc::from(uri.as_ref())),
                });
                resolved
            };
            status = SchemaStatus::from_resolution(&resolved);
            extend_diagnostics(&mut diagnostics, resolved.diagnostics);
            if let Some(schema) = &schema
                && diagnostics.len() < DIAGNOSTIC_LIMIT
            {
                extend_diagnostics(
                    &mut diagnostics,
                    fogbow_json::validate(&schema.set, schema.id, &document),
                );
            }
        } else {
            let association = Resolver::schema_association(
                &self.path,
                &self.root,
                &document,
                &self.configuration.mappings,
            );
            let uri = match (config_schema, association) {
                (Some(config), None | Some((_, SchemaSource::Catalogue))) => {
                    Some(config.uri().into())
                }
                (_, association) => association.map(|(uri, _)| uri),
            };
            if let Some(uri) = uri {
                status = SchemaStatus::TooLarge {
                    name: schema_name(&uri),
                    uri,
                };
            }
        }
        Validation {
            diagnostics,
            status: Some(status),
            schema,
        }
    }
}

fn extend_diagnostics(target: &mut Vec<Diagnostic>, entries: Vec<fogbow_json::Diagnostic>) {
    target.extend(
        entries
            .into_iter()
            .take(DIAGNOSTIC_LIMIT - target.len())
            .map(ui_diagnostic),
    );
}

fn ui_diagnostic(entry: fogbow_json::Diagnostic) -> Diagnostic {
    let severity = match entry.severity {
        fogbow_json::Severity::Error => Severity::Error,
        fogbow_json::Severity::Warning => Severity::Warning,
        fogbow_json::Severity::Info => Severity::Info,
    };
    Diagnostic::local(
        JSON_SERVER,
        entry.range,
        severity,
        "json",
        entry.keyword.map(str::to_owned),
        entry.message,
    )
}

pub(crate) fn schema_target(target: &str, home: Option<&Path>) -> Option<String> {
    if let Some(path) = target.strip_prefix("~/") {
        return Some(
            home?
                .join(path.trim_start_matches('/'))
                .to_str()?
                .to_owned(),
        );
    }
    if Path::new(target).is_absolute()
        || target.starts_with("http://")
        || target.starts_with("https://")
    {
        return Some(target.to_owned());
    }
    if let Some(config) = config_schemas::for_uri(target) {
        return Some(config.uri().to_owned());
    }
    fogbow_json::bundled_by_name(target)
        .or_else(|| fogbow_json::bundled_for_uri(target))
        .map(|schema| schema.uri.to_owned())
}

fn user_mappings(mappings: &SchemaMappings) -> Mappings {
    Mappings {
        user: mappings
            .0
            .iter()
            .map(|(pattern, schema)| Mapping {
                pattern: pattern.clone(),
                schema: schema.clone(),
            })
            .collect(),
        ..Default::default()
    }
}

mod config_schemas {
    use crate::state::{
        actions::ACTIONS,
        settings::{SETTINGS, SettingType},
    };
    use fogbow_json::{Resolver, SchemaId};
    use serde_json::{Map, Value, json};
    use std::path::Path;

    const SETTINGS_URI: &str = "fogbow://schemas/settings";
    const KEYMAP_URI: &str = "fogbow://schemas/keymap";
    const SETTINGS_NAME: &str = "Fogbow settings";
    const KEYMAP_NAME: &str = "Fogbow keymap";

    #[derive(Clone, Copy)]
    pub(super) enum ConfigSchema {
        Settings,
        Keymap,
    }

    impl ConfigSchema {
        pub(super) fn uri(self) -> &'static str {
            match self {
                Self::Settings => SETTINGS_URI,
                Self::Keymap => KEYMAP_URI,
            }
        }

        pub(super) fn register(self, resolver: &mut Resolver) -> SchemaId {
            resolver.schemas().lookup(self.uri()).unwrap_or_else(|| {
                let schema = match self {
                    Self::Settings => settings(),
                    Self::Keymap => keymap(),
                };
                resolver
                    .add_schema(self.uri(), &schema.to_string())
                    .expect("generated configuration schema compiles")
            })
        }
    }

    pub(super) fn for_uri(uri: &str) -> Option<ConfigSchema> {
        let uri = fogbow_json::canonical_schema_uri(uri);
        match uri.strip_suffix('#').unwrap_or(&uri) {
            SETTINGS_URI => Some(ConfigSchema::Settings),
            KEYMAP_URI => Some(ConfigSchema::Keymap),
            _ => None,
        }
    }

    pub(super) fn name(uri: &str) -> Option<&'static str> {
        for_uri(uri).map(|config| match config {
            ConfigSchema::Settings => SETTINGS_NAME,
            ConfigSchema::Keymap => KEYMAP_NAME,
        })
    }

    pub(super) fn for_path(directory: &Path, path: &Path) -> Option<ConfigSchema> {
        [
            ("settings.json", ConfigSchema::Settings),
            ("keymap.json", ConfigSchema::Keymap),
        ]
        .into_iter()
        .find_map(|(filename, schema)| {
            let configured = directory.join(filename);
            configured
                .canonicalize()
                .map_or(configured == path, |canonical| canonical == path)
                .then_some(schema)
        })
    }

    pub(super) fn settings() -> Value {
        let mut properties = Map::new();
        for spec in SETTINGS {
            let mut property = match spec.value_type {
                SettingType::Theme => {
                    json!({"type": "string", "enum": ["system", "light", "dark"]})
                }
                SettingType::BreadcrumbsPlacement => {
                    json!({"type": "string", "enum": ["bottom", "top"]})
                }
                SettingType::String => json!({"type": "string"}),
                SettingType::Integer => json!({"type": "integer"}),
                SettingType::Number => json!({"type": "number"}),
                SettingType::Boolean => json!({"type": "boolean"}),
                SettingType::Object => json!({
                    "type": "object",
                    "propertyNames": {"minLength": 1},
                    "additionalProperties": {
                        "type": "string",
                        "anyOf": [
                            {"pattern": "^(/|~/|https?://)"},
                            {"enum": catalogue_targets()},
                        ],
                    },
                }),
                SettingType::Quotes => {
                    json!({"type": "string", "enum": ["auto", "single", "double"]})
                }
                SettingType::Semicolons => {
                    json!({"type": "string", "enum": ["auto", "insert", "remove"]})
                }
                SettingType::TrailingCommas => {
                    json!({"type": "string", "enum": ["auto", "none", "multiline", "all"]})
                }
                SettingType::ImportPathStyle => {
                    json!({"type": "string", "enum": ["shortest", "relative", "non-relative", "project-relative"]})
                }
                SettingType::TailwindUnknownClass => {
                    json!({"type": "string", "enum": ["hint", "off"]})
                }
                SettingType::TodoPatterns => json!({
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "pattern": {"type": "string", "minLength": 1},
                            "caseSensitive": {"type": "boolean"},
                        },
                        "required": ["pattern", "caseSensitive"],
                        "additionalProperties": false,
                    },
                }),
                SettingType::KeepAwakeMode => {
                    json!({"type": "string", "enum": ["off", "whileRunning", "on"]})
                }
                SettingType::RustCheckCommand => {
                    json!({"type": "string", "enum": ["check", "clippy"]})
                }
                SettingType::AgentId => {
                    json!({"type": "string", "enum": ["claude", "gemini", "codex", "custom"]})
                }
                SettingType::AgentPermissionMode => {
                    json!({"type": "string", "enum": ["ask", "fullAccess"]})
                }
            };
            property["default"] = (spec.default)();
            property["description"] = json!(spec.description);
            if let Some((minimum, maximum)) = spec.range {
                property["minimum"] = json!(minimum);
                property["maximum"] = json!(maximum);
            }
            properties.insert(spec.key.to_owned(), property);
        }
        json!({
            "$id": SETTINGS_URI,
            "title": SETTINGS_NAME,
            "type": "object",
            "properties": properties,
            "additionalProperties": false,
        })
    }

    fn catalogue_targets() -> Vec<String> {
        fogbow_json::bundled()
            .iter()
            .flat_map(|schema| [schema.name.to_owned(), format!("{}.json", schema.name)])
            .collect()
    }

    pub(super) fn keymap() -> Value {
        let mut identifiers = Vec::with_capacity(ACTIONS.len() + 1);
        let mut descriptions = Vec::with_capacity(ACTIONS.len() + 1);
        for action in ACTIONS {
            identifiers.push(Some(action.identifier));
            descriptions.push(action.title);
        }
        identifiers.push(None);
        descriptions.push("Unbind the key.");
        json!({
            "$id": KEYMAP_URI,
            "title": KEYMAP_NAME,
            "type": "array",
            "items": {
                "type": "object",
                "required": ["key", "action"],
                "additionalProperties": false,
                "properties": {
                    "key": {"type": "string", "pattern": r"\S"},
                    "action": {
                        "type": ["string", "null"],
                        "enum": identifiers,
                        "enumDescriptions": descriptions,
                    },
                },
            },
        })
    }
}

#[cfg(test)]
#[path = "legacy_schema_uri_tests.rs"]
mod legacy_schema_uri_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn the_json_server_id_is_the_reserved_constant() {
        use fogbow_lsp::{
            discovery::Discovery,
            lifecycle::{Options, Server},
        };
        assert_eq!(JSON_SERVER.0, u64::MAX - 1);
        assert_ne!(JSON_SERVER, ServerId(u64::MAX));
        crate::state::lsp::tests::runtime().block_on(async {
            for _ in 0..3 {
                let (mut server, _events) = Server::start(
                    Discovery::NotFound("no server".into()),
                    Options::new(PathBuf::from("/"), "file:///".into()),
                );
                assert_ne!(JSON_SERVER, server.id());
                server.shutdown().await;
            }
        });
    }

    fn run(path: &str, dialect: JsonDialect, text: &str, mappings: &Mappings) -> Validation {
        Request {
            root: PathBuf::from("/project"),
            path: PathBuf::from(path),
            dialect,
            trusted: true,
            configuration: Arc::new(Configuration {
                revision: 0,
                mappings: mappings.clone(),
                ..Default::default()
            }),
        }
        .validate(&Mutex::default(), text)
    }

    #[test]
    fn core_diagnostics_map_severity_source_and_code() {
        let result = run(
            "package.json",
            JsonDialect::Json,
            r#"{"name": 27}"#,
            &Mappings::default(),
        );
        let entry = &result.diagnostics[0];
        assert_eq!(entry.server, JSON_SERVER);
        assert_eq!(entry.severity, Severity::Error);
        assert_eq!(entry.source.as_deref(), Some("json"));
        assert_eq!(entry.code.as_deref(), Some("type"));
        assert_eq!(entry.range, 9..11);
        let offline = run(
            "a.json",
            JsonDialect::Json,
            r#"{"$schema":"https://example.invalid/schema.json"}"#,
            &Mappings::default(),
        );
        assert_eq!(offline.diagnostics[0].severity, Severity::Info);
        assert_eq!(offline.diagnostics[0].code, None);
    }

    #[test]
    fn the_schema_status_names_the_schema_and_its_source() {
        let result = run(
            "package.json",
            JsonDialect::Json,
            "{}",
            &Mappings::default(),
        );
        let status = result.status.unwrap();
        assert_eq!(status.label(), "package");
        assert!(status.tooltip().unwrap().ends_with("bundled"));
        let offline = run(
            "a.json",
            JsonDialect::Json,
            r#"{"$schema":"https://example.invalid/custom.json"}"#,
            &Mappings::default(),
        )
        .status
        .unwrap();
        assert_eq!(offline.label(), "custom (offline)");
        assert_eq!(
            offline.tooltip().as_deref(),
            Some("Schema not available offline: https://example.invalid/custom.json")
        );
        assert_eq!(SchemaStatus::None.label(), "No schema");
        assert_eq!(SchemaStatus::None.tooltip(), None);
    }

    #[test]
    fn document_schema_overrides_mapping_and_mapping_overrides_bundle() {
        use fogbow_json::{Mapping, bundled_by_name};
        let schema = |name| bundled_by_name(name).unwrap().uri;
        let mappings = Mappings {
            user: vec![Mapping {
                pattern: "package.json".into(),
                schema: schema("tsconfig").into(),
            }],
            ..Default::default()
        };
        let resolve = |text| {
            run("package.json", JsonDialect::Json, text, &mappings)
                .status
                .unwrap()
        };
        assert_eq!(
            resolve("{}"),
            SchemaStatus::Resolved {
                name: "tsconfig".into(),
                uri: schema("tsconfig").into(),
                source: SchemaSource::UserMapping
            }
        );
        let text = format!(r#"{{"$schema":"{}"}}"#, schema("package"));
        assert_eq!(
            resolve(&text),
            SchemaStatus::Resolved {
                name: "package".into(),
                uri: schema("package").into(),
                source: SchemaSource::Document
            }
        );
    }

    #[test]
    fn files_over_the_size_cap_get_syntax_diagnostics_only() {
        let mut text = " ".repeat(SCHEMA_SIZE_LIMIT);
        text.push_str(r#"{"name": 7,}"#);
        let capped = run(
            "package.json",
            JsonDialect::Json,
            &text,
            &Mappings::default(),
        );
        assert!(capped.schema.is_none());
        let status = capped.status.unwrap();
        assert_eq!(status.label(), "package (too large)");
        assert!(
            status.tooltip().unwrap().contains("too large to validate"),
            "status should explain the size limit"
        );
        assert_eq!(capped.diagnostics.len(), 1);
        assert_eq!(
            capped.diagnostics[0].message,
            "Trailing commas are not allowed in JSON"
        );
        assert_eq!(&text[capped.diagnostics[0].range.clone()], ",");
        assert_eq!(capped.diagnostics[0].code, None);
    }

    #[test]
    fn diagnostic_batches_are_capped_at_one_thousand_with_syntax_first() {
        let mut text = String::from("{\"name\":7,\"bad\":[");
        text.push_str(&"/* forbidden */ 0,".repeat(DIAGNOSTIC_LIMIT + 10));
        text.push_str("0]}");
        let capped = run(
            "package.json",
            JsonDialect::Json,
            &text,
            &Mappings::default(),
        );
        assert_eq!(capped.diagnostics.len(), DIAGNOSTIC_LIMIT);
        assert!(capped.diagnostics.iter().all(|entry| entry.code.is_none()));
    }

    #[test]
    fn fogbow_user_config_files_are_jsonc() {
        let temp = tempfile::tempdir().unwrap();
        let settings = temp.path().join("settings.json");
        let keymap = temp.path().join("keymap.json");
        for path in [&settings, &keymap] {
            std::fs::write(path, "{}").unwrap();
        }
        let configs = CommentConfigPaths::new(temp.path());
        for path in [&settings, &keymap] {
            assert_eq!(dialect(path, Some(&configs)), Some(JsonDialect::Jsonc));
        }
    }

    #[test]
    fn targets_translate_paths_urls_and_catalog_names() {
        let home = Some(Path::new("/home/user"));
        for (target, expected) in [
            ("/tmp/schema.json", "/tmp/schema.json"),
            ("~/schemas/app.json", "/home/user/schemas/app.json"),
            (
                "http://example.invalid/app.json",
                "http://example.invalid/app.json",
            ),
            (
                "https://example.invalid/app.json",
                "https://example.invalid/app.json",
            ),
            (
                "package",
                fogbow_json::bundled_by_name("package").unwrap().uri,
            ),
        ] {
            assert_eq!(
                schema_target(target, home).as_deref(),
                Some(expected),
                "{target}"
            );
        }
        assert_eq!(schema_target("relative/app.json", home), None);
        assert_eq!(schema_target("~/app.json", None), None);
    }

    #[test]
    fn precedence_is_schema_then_user_mapping_then_catalog() {
        use super::super::settings;
        let settings = settings::load(
            &Default::default(),
            Some(
                r#"{
            "json.schemas": {
                "[": "babelrc",
                "package.*": "tsconfig",
                "*.json": "jsconfig"
            }
        }"#,
            ),
        )
        .unwrap();
        let mappings = user_mappings(&settings.json_schemas);
        assert!(mappings.project.is_empty());
        let resolve = |text: &str, mappings: &Mappings| {
            run("package.json", JsonDialect::Json, text, mappings)
        };
        let catalog = resolve("{}", &Mappings::default()).status.unwrap();
        assert_eq!(catalog.label(), "package");
        let mapped = resolve("{}", &mappings);
        assert_eq!(mapped.status.unwrap().label(), "tsconfig");
        assert!(
            mapped
                .diagnostics
                .iter()
                .any(|entry| entry.severity == Severity::Warning)
        );
        let explicit = resolve(
            r#"{"$schema":"https://json.schemastore.org/package.json"}"#,
            &mappings,
        );
        assert!(matches!(explicit.status, Some(SchemaStatus::Resolved {
            name, source: SchemaSource::Document, ..
        }) if name == "package"));
    }

    fn schema_errors(schema: serde_json::Value, source: &str) -> Vec<fogbow_json::Diagnostic> {
        let mut resolver = Resolver::new();
        let id = resolver
            .add_schema("https://example.invalid/schema", &schema.to_string())
            .unwrap();
        let document = fogbow_json::parse(source, Mode::Jsonc);
        assert!(document.diagnostics().is_empty());
        fogbow_json::validate(resolver.schemas(), id, &document)
    }

    #[test]
    fn the_generated_settings_schema_matches_the_registry() {
        use super::super::settings::{self, SETTINGS};
        let schema = config_schemas::settings();
        let properties = schema["properties"]
            .as_object()
            .expect("settings properties");
        assert_eq!(properties.len(), SETTINGS.len());
        assert_eq!(schema["additionalProperties"], false);
        for spec in SETTINGS {
            let property = &properties[spec.key];
            assert_eq!(property["default"], (spec.default)());
            assert_eq!(property["description"], spec.description);
            if let Some((min, max)) = spec.range {
                assert_eq!(property["minimum"].as_f64(), Some(min));
                assert_eq!(property["maximum"].as_f64(), Some(max));
            }
        }
        let default = settings::default_file();
        settings::load(&Default::default(), Some(&default)).unwrap();
        assert!(schema_errors(schema.clone(), &default).is_empty());
        for source in [
            r#"{"theme": "invalid"}"#,
            r#"{"editor.fontSize": 33}"#,
            r#"{"json.schemas": {"*.json": 7}}"#,
            r#"{"json.schemas": {"*.json": ""}}"#,
            r#"{"json.schemas": {"": "package"}}"#,
        ] {
            assert!(
                settings::load(&Default::default(), Some(source)).is_err(),
                "{source}"
            );
            assert!(
                !schema_errors(schema.clone(), source).is_empty(),
                "{source}"
            );
        }
        for theme in ["system", "light", "dark"] {
            assert!(schema_errors(schema.clone(), &format!(r#"{{"theme":"{theme}"}}"#)).is_empty());
        }
    }

    #[test]
    fn the_generated_keymap_schema_lists_every_action_identifier() {
        use super::super::actions::ACTIONS;
        let schema = config_schemas::keymap();
        let action = &schema["items"]["properties"]["action"];
        let identifiers = action["enum"].as_array().expect("action enum");
        let descriptions = action["enumDescriptions"]
            .as_array()
            .expect("action descriptions");
        assert_eq!(identifiers.len(), ACTIONS.len() + 1);
        assert_eq!(identifiers.len(), descriptions.len());
        for ((identifier, description), spec) in identifiers.iter().zip(descriptions).zip(ACTIONS) {
            assert_eq!(identifier, spec.identifier);
            assert_eq!(description, spec.title);
        }
        assert!(identifiers.last().unwrap().is_null());
        assert!(
            schema_errors(schema.clone(), r#"[{"key":"cmd-j","action":"GoToFile"}]"#).is_empty()
        );
        for source in [
            r#"[{"key":"cmd-j","action":"Unknown"}]"#,
            r#"[{"key":"cmd-j"}]"#,
            r#"[{"action":"GoToFile"}]"#,
            r#"[{"key":7,"action":"GoToFile"}]"#,
            r#"[{"key":"cmd-j","action":"GoToFile","extra":1}]"#,
        ] {
            assert!(
                super::super::keymap::load(&Default::default(), Some(source)).is_err(),
                "{source}"
            );
            assert!(
                !schema_errors(schema.clone(), source).is_empty(),
                "{source}"
            );
        }
    }

    #[test]
    fn settings_schema_rejects_relative_schema_targets_and_accepts_supported_targets() {
        use super::super::settings;

        let schema = config_schemas::settings();
        let relative = r#"{"json.schemas":{"*.json":"schema.json"}}"#;
        assert!(settings::load(&Default::default(), Some(relative)).is_err());
        assert!(!schema_errors(schema.clone(), relative).is_empty());
        for target in [
            "/schema.json",
            "~/schema.json",
            "http://example.org/schema",
            "https://example.org/schema",
            "package",
            "package.json",
        ] {
            let source = serde_json::json!({"json.schemas": {"*.json": target}}).to_string();
            assert!(settings::load(&Default::default(), Some(&source)).is_ok());
            assert!(
                schema_errors(schema.clone(), &source).is_empty(),
                "{target}"
            );
        }
        assert!(schema_errors(schema, &settings::default_file()).is_empty());
    }

    #[test]
    fn keymap_schema_rejects_whitespace_only_chords() {
        use super::super::keymap;

        let source = r#"[{"key":" \t\u2003","action":"GoToFile"}]"#;
        let schema = config_schemas::keymap();
        assert!(keymap::load(&Default::default(), Some(source)).is_err());
        assert!(!schema_errors(schema.clone(), source).is_empty());
        assert!(keymap::load(&Default::default(), Some("[]")).is_ok());
        assert!(schema_errors(schema, "[]").is_empty());
    }

    #[test]
    fn the_generated_keymap_schema_accepts_null_to_unbind() {
        let source = r#"[{"key":"cmd-p","action":null,},]"#;
        super::super::keymap::load(&Default::default(), Some(source)).unwrap();
        assert!(schema_errors(config_schemas::keymap(), source).is_empty());
    }

    #[test]
    fn the_settings_schema_offers_both_breadcrumb_placements() {
        let schema = config_schemas::settings();
        let placement = &schema["properties"]["editor.breadcrumbs.placement"];
        assert_eq!(placement["enum"], serde_json::json!(["bottom", "top"]));
        assert!(!schema_errors(schema, r#"{"editor.breadcrumbs.placement":"middle"}"#,).is_empty());
    }

    #[test]
    fn the_settings_schema_offers_code_style_enum_values() {
        let schema = config_schemas::settings();
        for (key, words) in [
            ("codeStyle.quotes", &["auto", "single", "double"][..]),
            ("codeStyle.semicolons", &["auto", "insert", "remove"][..]),
            (
                "codeStyle.trailingCommas",
                &["auto", "none", "multiline", "all"][..],
            ),
            (
                "codeStyle.importPathStyle",
                &["shortest", "relative", "non-relative", "project-relative"][..],
            ),
        ] {
            assert_eq!(schema["properties"][key]["enum"], serde_json::json!(words));
            let source = serde_json::json!({key: "unknown"}).to_string();
            assert!(!schema_errors(schema.clone(), &source).is_empty(), "{key}");
        }
    }

    #[test]
    fn the_json_settings_schema_checks_todo_pattern_shape() {
        let schema = config_schemas::settings();
        assert_eq!(
            schema["properties"]["todo.patterns"]["default"],
            serde_json::json!([])
        );
        for value in ["[]", r#"[{"pattern":"NOTE","caseSensitive":false}]"#] {
            let source = format!(r#"{{"todo.patterns":{value}}}"#);
            assert!(schema_errors(schema.clone(), &source).is_empty(), "{value}");
        }
        for value in [
            "{}",
            r#"[{"pattern":"NOTE"}]"#,
            r#"[{"pattern":"NOTE","caseSensitive":"false"}]"#,
            r#"[{"pattern":"","caseSensitive":false}]"#,
        ] {
            let source = format!(r#"{{"todo.patterns":{value}}}"#);
            assert!(
                !schema_errors(schema.clone(), &source).is_empty(),
                "{value}"
            );
        }
    }
}
