use std::{
    panic::{self, UnwindSafe},
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    thread,
    time::{Duration, Instant},
};

use tempest_db::{
    Credentials, DataSource, EngineKind, ResultSet, SafeMode, Secret, Service, Session, Sources,
    StatementStatus, Tls, live_threads,
};
use tempest_project::TrustStore;

const SAMPLE_FILE: &str = "sample.sqlite";
pub const SOURCE_ID: &str = "sample";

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

    pub fn sqlite() -> Self {
        let project = Self::new();
        seed_sqlite(&project.sqlite_path());
        let mut config = source(EngineKind::Sqlite);
        config.path = Some(SAMPLE_FILE.into());
        Sources::new(project.root.path())
            .save(project.app_support.path(), "sample", &config)
            .unwrap();
        TrustStore::load(project.app_support.path())
            .trust(project.root.path())
            .unwrap();
        project
    }

    pub fn sqlite_path(&self) -> PathBuf {
        self.root.path().join(SAMPLE_FILE)
    }

    pub fn postgres(port: u16, tls: Tls) -> Self {
        Self::postgres_with("127.0.0.1", port, tls, "loopback".into(), None)
    }

    pub fn postgres_with(
        host: &str,
        port: u16,
        tls: Tls,
        user: String,
        database: Option<String>,
    ) -> Self {
        Self::network(EngineKind::Postgres, host, port, tls, user, database)
    }

    pub fn network(
        engine: EngineKind,
        host: &str,
        port: u16,
        tls: Tls,
        user: String,
        database: Option<String>,
    ) -> Self {
        let project = Self::new();
        let mut config = source(engine);
        config.host = Some(host.into());
        config.port = Some(port);
        config.tls = Some(tls);
        config.user = Some(user);
        config.database = database;
        Sources::new(project.root.path())
            .save(project.app_support.path(), SOURCE_ID, &config)
            .unwrap();
        project
    }

    pub fn trust(&self) {
        TrustStore::load(self.app_support.path())
            .trust(self.root.path())
            .unwrap();
    }

    pub fn source(&self) -> DataSource {
        Sources::new(self.root.path())
            .load()
            .unwrap()
            .remove(SOURCE_ID)
            .unwrap()
    }

    pub fn open_sqlite(&self, service: &Service) -> Session {
        service.open(self.root.path(), "sample").unwrap()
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

pub fn seed_sqlite(path: &Path) {
    rusqlite::Connection::open(path)
        .unwrap()
        .execute_batch(include_str!("../../../../fixtures/db/sample.sql"))
        .unwrap();
}

pub fn with_sqlite<T>(test: impl FnOnce(&Project, &Service) -> T + UnwindSafe) -> T {
    with_thread_check(|| {
        let project = Project::sqlite();
        let service = Service::new(project.app_support.path(), SafeMode::default()).unwrap();
        test(&project, &service)
    })
}

pub fn expect_rows(status: StatementStatus) -> ResultSet {
    let StatementStatus::Rows(result) = status else {
        panic!("expected a result set, got {status:?}");
    };
    result
}

static THREAD_TESTS: Mutex<()> = Mutex::new(());

pub fn with_thread_check<T>(test: impl FnOnce() -> T + UnwindSafe) -> T {
    let _exclusive = THREAD_TESTS.lock().unwrap_or_else(PoisonError::into_inner);
    let result = panic::catch_unwind(test);
    assert_no_live_threads();
    match result {
        Ok(result) => result,
        Err(failure) => panic::resume_unwind(failure),
    }
}

pub fn assert_no_live_threads() {
    let deadline = Instant::now() + Duration::from_secs(2);
    while live_threads() != 0 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(live_threads(), 0, "database workers are still running");
}
