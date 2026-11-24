use std::path::{Path, PathBuf};

use tempest_project::TrustStore;

use crate::service::Operation;
use crate::{Credentials, DataSource, Error, PrivateStore, SafeMode, Sources};

#[derive(Clone, Debug)]
pub struct Gate {
    app_support: PathBuf,
    safe_mode: SafeMode,
}

impl Gate {
    pub fn new(app_support: &Path, safe_mode: SafeMode) -> Self {
        Self {
            app_support: app_support.to_owned(),
            safe_mode,
        }
    }

    pub fn admit(&self, project_root: &Path, source_id: &str) -> Result<Admission, Error> {
        let operation = self.safe_mode.operation();
        operation.check()?;
        let project_root = project_root.canonicalize().map_err(|_| Error::Untrusted)?;
        if !TrustStore::load(&self.app_support).is_trusted(&project_root) {
            return Err(Error::Untrusted);
        }
        let source = Sources::new(&project_root)
            .load()?
            .remove(source_id)
            .ok_or(Error::UnknownSource)?;
        let credentials = PrivateStore::new(&project_root, &self.app_support)?
            .load_for_source(source_id, &source)?;
        Ok(Admission(
            (project_root, source, credentials),
            self.safe_mode.clone(),
            operation,
        ))
    }
}

/// A one-use permit for a configured data source.
///
/// ```compile_fail,E0423
/// use std::path::PathBuf;
/// use tempest_db::{Admission, Credentials, DataSource, EngineKind, SafeMode};
///
/// let source = DataSource {
///     name: "Sample".into(), engine: EngineKind::Sqlite, path: Some("sample.db".into()),
///     host: None, port: None, database: None, user: None, tls: None,
/// };
/// let _permit = Admission((PathBuf::new(), source, Credentials::default()), SafeMode::default());
/// ```
///
/// ```
/// use tempest_db::{DataSource, EngineKind, Gate, SafeMode, Sources};
/// use tempest_project::TrustStore;
///
/// let project = tempfile::tempdir()?;
/// let app_support = tempfile::tempdir()?;
/// TrustStore::load(app_support.path()).trust(project.path())?;
/// let source = DataSource {
///     name: "Sample".into(), engine: EngineKind::Sqlite, path: Some("sample.db".into()),
///     host: None, port: None, database: None, user: None, tls: None,
/// };
/// Sources::new(project.path()).save(app_support.path(), "sample", &source)?;
/// let gate = Gate::new(app_support.path(), SafeMode::default());
/// let permit = gate.admit(project.path(), "sample")?;
/// assert_eq!(permit.source(), &source);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct Admission((PathBuf, DataSource, Credentials), SafeMode, Operation);

impl Admission {
    pub fn project_root(&self) -> &Path {
        &self.0.0
    }

    pub fn source(&self) -> &DataSource {
        &self.0.1
    }

    pub fn credentials(&self) -> &Credentials {
        &self.0.2
    }

    pub(crate) fn safe_mode(&self) -> &SafeMode {
        &self.1
    }

    pub(crate) fn operation(&self) -> &Operation {
        &self.2
    }
}
