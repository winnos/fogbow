//! On-disk compiler diagnostics, separate from every document's live diagnostics.
use std::{collections::BTreeMap, path::PathBuf};

use tempest_format::TscDiagnostic;

#[derive(Debug, Default, PartialEq, Eq)]
pub enum Status {
    Off,
    Untrusted,
    Unavailable(String),
    Checking,
    #[default]
    Done,
    Failed(String),
}

impl Status {
    pub(crate) fn message(&self) -> Option<&str> {
        match self {
            Self::Off => Some("Project check is off (problems.projectErrors)"),
            Self::Untrusted => Some(
                "This folder is not trusted. Reopen it and choose Trust to check the whole project.",
            ),
            Self::Unavailable(reason) | Self::Failed(reason) => Some(reason),
            Self::Checking => Some("Checking project…"),
            Self::Done => None,
        }
    }
}

#[derive(Default)]
pub struct ProjectProblems {
    pub(crate) rows: BTreeMap<Option<PathBuf>, Vec<TscDiagnostic>>,
    pub(crate) status: Status,
    pub(crate) revision: u64,
    pub(crate) source: Source,
}

impl ProjectProblems {
    pub(crate) fn replace(&mut self, rows: Vec<TscDiagnostic>) {
        self.rows.clear();
        for row in rows {
            let path = row.location.as_ref().map(|location| location.path.clone());
            self.rows.entry(path).or_default().push(row);
        }
        for rows in self.rows.values_mut() {
            rows.sort_by_key(|row| {
                row.location
                    .as_ref()
                    .map(|location| (location.line, location.column))
            });
        }
        self.revision += 1;
    }

    pub(crate) fn clear(&mut self) {
        if !self.rows.is_empty() {
            self.replace(Vec::new());
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) enum Source {
    #[default]
    Check,
    Compile(PathBuf),
}
