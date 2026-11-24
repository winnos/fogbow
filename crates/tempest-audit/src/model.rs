use std::path::PathBuf;

use serde::Deserialize;
use tempest_run::PackageManager;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuditReport {
    pub manager: PackageManager,
    /// The project's declared version or a version returned by a manager probe.
    pub manager_version: Option<String>,
    pub package_dir: PathBuf,
    pub findings: Vec<DependencyFinding>,
    pub unmapped: Vec<AdvisoryHit>,
    pub warnings: Vec<AuditWarning>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DependencyFinding {
    pub dependency: DeclaredDependency,
    pub hits: Vec<AdvisoryHit>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeclaredDependency {
    pub name: String,
    pub section: DependencySection,
    pub declared: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DependencySection {
    Dependencies,
    Dev,
    Optional,
    Peer,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdvisoryHit {
    pub advisory: Advisory,
    pub package: String,
    pub installed: Vec<String>,
    /// An unmapped hit can have no known path.
    pub relation: Option<Relation>,
    pub fix: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Advisory {
    pub id: String,
    pub title: String,
    pub url: Option<String>,
    pub severity: Severity,
    pub vulnerable_range: String,
    pub cves: Vec<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Low,
    Moderate,
    High,
    Critical,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Relation {
    Direct,
    Transitive { path: Vec<String> },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AuditWarning {
    GraphUnavailable,
    MalformedLine { line: usize },
    UnmappedAdvisory { package: String, id: String },
    UnresolvedAdvisory { package: String, via: String },
}
