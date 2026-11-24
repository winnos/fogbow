//! Package-manager dependency audits for Tempest.

mod manifest;
mod model;
#[cfg(test)]
mod npm;
#[cfg(test)]
mod parser;

#[cfg(test)]
#[path = "../tests/audit/npm.rs"]
mod npm_tests;

pub use manifest::{ManifestError, read_declared_dependencies};
pub use model::{
    Advisory, AdvisoryHit, AuditReport, AuditWarning, DeclaredDependency, DependencyFinding,
    DependencySection, Relation, Severity,
};
pub use tempest_run::PackageManager;
