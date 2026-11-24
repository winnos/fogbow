use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use tempest_project::TrustStore;

use crate::{Credentials, DataSource, Error, PrivateStore, Sources};

/// Transient application state shared by the database gate and its callers.
#[derive(Clone, Debug, Default)]
pub struct SafeMode(Arc<AtomicBool>);

impl SafeMode {
    pub fn is_enabled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.0.store(enabled, Ordering::SeqCst);
    }
}

#[derive(Debug)]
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
        if self.safe_mode.is_enabled() {
            return Err(Error::SafeMode);
        }
        let project_root = project_root.canonicalize().map_err(|_| Error::Untrusted)?;
        if !TrustStore::load(&self.app_support).is_trusted(&project_root) {
            return Err(Error::Untrusted);
        }
        let source = Sources::new(&project_root)
            .load()?
            .remove(source_id)
            .ok_or(Error::UnknownSource)?;
        let credentials = PrivateStore::new(&project_root, &self.app_support)?.load(source_id)?;
        Ok(Admission((project_root, source, credentials)))
    }
}

/// A one-use permit for a configured data source.
///
/// ```compile_fail,E0423
/// use std::path::PathBuf;
/// use tempest_db::{Admission, Credentials, DataSource, EngineKind};
///
/// let source = DataSource {
///     name: "Sample".into(), engine: EngineKind::Sqlite, path: Some("sample.db".into()),
///     host: None, port: None, database: None, user: None, tls: None,
/// };
/// let _permit = Admission((PathBuf::new(), source, Credentials::default()));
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
/// Sources::new(project.path()).save("sample", &source)?;
/// let gate = Gate::new(app_support.path(), SafeMode::default());
/// let permit = gate.admit(project.path(), "sample")?;
/// assert_eq!(permit.source(), &source);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct Admission((PathBuf, DataSource, Credentials));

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
}
