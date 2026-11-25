use super::popup::Item;
use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
};

const PROJECT_TSDK: &str = "node_modules/typescript/lib";
const TRUST_REQUIRED: &str = "Requires a trusted folder";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    Automatic,
    Project,
    Launcher,
    Configured,
}

pub(crate) struct Row {
    pub item: Item,
    pub source: Source,
    pub tsdk: String,
    pub current: bool,
    pub reason: Option<&'static str>,
    pub metadata: Option<String>,
}

impl Row {
    pub(crate) fn annotation(&self) -> Option<&'static str> {
        match (self.current, self.reason) {
            (true, Some(TRUST_REQUIRED)) => Some("Current · Requires a trusted folder"),
            (true, _) => Some("Current"),
            (false, reason) => reason,
        }
    }
}

pub(crate) fn expand_tsdk(value: &str) -> Option<PathBuf> {
    if value.is_empty() {
        return None;
    }
    if let Some(relative) = value.strip_prefix("~/")
        && let Some(home) = std::env::home_dir()
    {
        return Some(home.join(relative));
    }
    Some(value.into())
}

pub(crate) fn rows(root: Option<&Path>, trusted: bool, path: &OsStr, current: &str) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut add = |source, text, tsdk, metadata, reason: Option<&'static str>| {
        let is_current = current == tsdk && !rows.iter().any(|row: &Row| row.current);
        rows.push(Row {
            item: Item {
                text,
                enabled: reason.is_none(),
            },
            source,
            tsdk,
            current: is_current,
            reason,
            metadata,
        });
    };
    add(
        Source::Automatic,
        "Automatic".into(),
        String::new(),
        None,
        None,
    );
    if let Some(root) = root.and_then(|root| root.canonicalize().ok()) {
        let project = root.join(PROJECT_TSDK);
        if project
            .join("tsserver.js")
            .canonicalize()
            .is_ok_and(|file| file.starts_with(&root) && file.is_file())
        {
            let path = "node_modules/typescript";
            let metadata = version(&project)
                .map_or_else(|| path.into(), |version| format!("{path} ({version})"));
            add(
                Source::Project,
                "Project".into(),
                PROJECT_TSDK.into(),
                Some(metadata),
                (!trusted).then_some(TRUST_REQUIRED),
            );
        }
        if let Some(file) = tempest_lsp::discovery::launcher_tsserver_path(&root, trusted, path)
            && let Some(lib) = file.parent()
            && let Some(tsdk) = lib.strip_prefix(&root).unwrap_or(lib).to_str()
        {
            add(
                Source::Launcher,
                "Language server’s TypeScript".into(),
                tsdk.into(),
                version(lib),
                None,
            );
        }
    }
    if !rows.iter().any(|row| row.current) {
        rows.push(Row {
            item: Item {
                text: format!("Current setting ({current})"),
                enabled: false,
            },
            source: Source::Configured,
            tsdk: current.into(),
            current: true,
            reason: None,
            metadata: None,
        });
    }
    rows
}

fn version(lib: &Path) -> Option<String> {
    lib.parent()
        .and_then(|package| fs::read(package.join("package.json")).ok())
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|json| json["version"].as_str().map(str::to_owned))
}
