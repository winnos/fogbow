//! Toolkit-independent JSON validation requests and results.
use crate::state::diagnostics::{Diagnostic, Severity};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tempest_json::{Mappings, Mode, Resolved, Resolver, SchemaId, SchemaSet, SchemaSource};
use tempest_lsp::lifecycle::ServerId;
use tempest_syntax::{
    CommentConfigPaths, JsonDialect, json_dialect, json_needs_probe, looks_like_json,
};

pub const JSON_SERVER: ServerId = ServerId(u64::MAX - 1);
pub const SCHEMA_SIZE_LIMIT: usize = 2 * 1024 * 1024;
pub const DIAGNOSTIC_LIMIT: usize = 1_000;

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
}

impl SchemaStatus {
    pub fn label(&self) -> String {
        match self {
            Self::None => "No schema".into(),
            Self::Resolved { name, .. } => name.clone(),
            Self::Offline { name, .. } => format!("{name} (offline)"),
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
                    SchemaSource::Catalogue => "bundled",
                };
                Some(format!("{uri}\n{origin}"))
            }
            Self::Offline { uri, .. } => Some(format!("Schema not available offline: {uri}")),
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
            .any(|entry| entry.severity == tempest_json::Severity::Info)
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
    if let Some(schema) = tempest_json::bundled_for_uri(uri) {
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

pub(crate) type SchemaSnapshot = (SchemaId, Arc<SchemaSet>);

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
        if json_needs_probe(&self.path) && !looks_like_json(text) {
            return Validation {
                diagnostics: Vec::new(),
                status: None,
                schema: None,
            };
        }
        let mode = match self.dialect {
            JsonDialect::Json => Mode::Json,
            JsonDialect::Jsonc => Mode::Jsonc,
            JsonDialect::Json5 => Mode::Json5,
        };
        let document = tempest_json::parse(text, mode);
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
                let resolved = worker.resolver.resolve(
                    &self.path,
                    &self.root,
                    &document,
                    &self.configuration.mappings,
                );
                schema = resolved
                    .schema
                    .map(|id| (id, Arc::new(worker.resolver.schemas().snapshot())));
                resolved
            };
            status = SchemaStatus::from_resolution(&resolved);
            extend_diagnostics(&mut diagnostics, resolved.diagnostics);
            if let Some((id, set)) = &schema
                && diagnostics.len() < DIAGNOSTIC_LIMIT
            {
                extend_diagnostics(
                    &mut diagnostics,
                    tempest_json::validate(set, *id, &document),
                );
            }
        }
        Validation {
            diagnostics,
            status: Some(status),
            schema,
        }
    }
}

fn extend_diagnostics(target: &mut Vec<Diagnostic>, entries: Vec<tempest_json::Diagnostic>) {
    target.extend(
        entries
            .into_iter()
            .take(DIAGNOSTIC_LIMIT - target.len())
            .map(ui_diagnostic),
    );
}

fn ui_diagnostic(entry: tempest_json::Diagnostic) -> Diagnostic {
    let severity = match entry.severity {
        tempest_json::Severity::Error => Severity::Error,
        tempest_json::Severity::Warning => Severity::Warning,
        tempest_json::Severity::Info => Severity::Info,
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn the_json_server_id_is_the_reserved_constant() {
        use tempest_lsp::{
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
        use tempest_json::{Mapping, bundled_by_name};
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
        assert_eq!(capped.status, Some(SchemaStatus::None));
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
    fn tempest_user_config_files_are_jsonc() {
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
}
