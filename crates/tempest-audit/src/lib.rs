//! Package-manager dependency audits for Tempest.

#[cfg(any(test, unix))]
mod berry;
#[cfg(unix)]
mod launch;
mod manifest;
mod model;
#[cfg(any(test, unix))]
mod npm;
#[cfg(any(test, unix))]
mod parser;
#[cfg(any(test, unix))]
mod v1;

#[cfg(test)]
#[path = "../tests/audit/berry.rs"]
mod berry_tests;
#[cfg(all(test, unix))]
#[path = "../tests/audit/launch.rs"]
mod launch_tests;
#[cfg(test)]
#[path = "../tests/audit/npm.rs"]
mod npm_tests;
#[cfg(all(test, unix))]
#[path = "../tests/audit/support.rs"]
mod support;
#[cfg(test)]
#[path = "../tests/audit/v1.rs"]
mod v1_tests;

#[cfg(unix)]
pub use launch::{AuditError, AuditRequest, audit, audit_cancellable};
pub use manifest::{ManifestError, read_declared_dependencies};
pub use model::{
    Advisory, AdvisoryHit, AuditReport, AuditWarning, DeclaredDependency, DependencyFinding,
    DependencySection, Relation, Severity,
};
pub use tempest_run::PackageManager;
