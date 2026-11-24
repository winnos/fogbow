//! Package-manager dependency audits for Tempest.

#[cfg(test)]
mod berry;
mod manifest;
mod model;
#[cfg(test)]
mod npm;
#[cfg(test)]
mod parser;
#[cfg(test)]
mod v1;

#[cfg(test)]
#[path = "../tests/audit/berry.rs"]
mod berry_tests;
#[cfg(test)]
#[path = "../tests/audit/npm.rs"]
mod npm_tests;
#[cfg(test)]
#[path = "../tests/audit/v1.rs"]
mod v1_tests;

pub use manifest::{ManifestError, read_declared_dependencies};
pub use model::{
    Advisory, AdvisoryHit, AuditReport, AuditWarning, DeclaredDependency, DependencyFinding,
    DependencySection, Relation, Severity,
};
pub use tempest_run::PackageManager;
