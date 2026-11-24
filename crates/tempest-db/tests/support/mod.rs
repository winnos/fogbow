use tempest_db::{DataSource, EngineKind};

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
