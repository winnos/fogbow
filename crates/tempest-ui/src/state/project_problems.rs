//! On-disk compiler diagnostics, separate from every document's live diagnostics.
use std::{collections::BTreeMap, path::PathBuf};

use tempest_format::TscDiagnostic;

#[cfg(test)]
thread_local! {
    pub(crate) static GROUPING: std::cell::RefCell<Option<Box<dyn Fn()>>> =
        const { std::cell::RefCell::new(None) };
}

pub(crate) type DiagnosticGroups = BTreeMap<Option<PathBuf>, Vec<TscDiagnostic>>;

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
    pub(crate) rows: DiagnosticGroups,
    pub(crate) status: Status,
    pub(crate) revision: u64,
    pub(crate) source: Source,
}

impl ProjectProblems {
    pub(crate) fn replace(&mut self, rows: Vec<TscDiagnostic>) {
        self.replace_grouped(Self::group(rows));
    }

    pub(crate) fn group(rows: Vec<TscDiagnostic>) -> DiagnosticGroups {
        #[cfg(test)]
        GROUPING.with_borrow(|probe| {
            if let Some(probe) = probe {
                probe();
            }
        });
        let mut groups = DiagnosticGroups::new();
        for row in rows {
            let path = row.location.as_ref().map(|location| location.path.clone());
            groups.entry(path).or_default().push(row);
        }
        for rows in groups.values_mut() {
            rows.sort_by_key(|row| {
                row.location
                    .as_ref()
                    .map(|location| (location.line, location.column))
            });
        }
        groups
    }

    pub(crate) fn replace_grouped(&mut self, groups: DiagnosticGroups) {
        self.rows = groups;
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
