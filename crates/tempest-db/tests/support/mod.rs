use tempest_db::{Credentials, DataSource, EngineKind, Secret};

pub struct Project {
    pub root: tempfile::TempDir,
    pub app_support: tempfile::TempDir,
}

impl Project {
    pub fn new() -> Self {
        Self {
            root: tempfile::tempdir().unwrap(),
            app_support: tempfile::tempdir().unwrap(),
        }
    }

    pub fn marker(&self) -> String {
        format!(
            "unusable-test-marker-{}",
            self.root.path().file_name().unwrap().to_string_lossy()
        )
    }

    pub fn credentials(&self) -> Credentials {
        Credentials {
            password: Some(Secret::new(self.marker())),
            user: Some("private-reader".into()),
        }
    }
}

pub fn source(engine: EngineKind) -> DataSource {
    DataSource {
        name: "Sample".into(),
        engine,
        path: None,
        host: None,
        port: None,
        database: None,
        user: None,
        tls: None,
    }
}
