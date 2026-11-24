//! Package-manager dependency audits for Tempest.

mod manifest;
mod model;

pub use manifest::{ManifestError, read_declared_dependencies};
pub use model::{
    Advisory, AdvisoryHit, AuditReport, AuditWarning, DeclaredDependency, DependencyFinding,
    DependencySection, Relation, Severity,
};
pub use tempest_run::PackageManager;
