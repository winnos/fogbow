use std::{
    panic::{self, UnwindSafe},
    path::Path,
    sync::{Mutex, PoisonError},
    thread,
    time::{Duration, Instant},
};

use tempest_db::{Credentials, DataSource, EngineKind, Secret, live_threads};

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

pub fn seed_sqlite(path: &Path) {
    rusqlite::Connection::open(path)
        .unwrap()
        .execute_batch(include_str!("../../../../fixtures/db/sample.sql"))
        .unwrap();
}

static THREAD_TESTS: Mutex<()> = Mutex::new(());

pub fn with_thread_check(test: impl FnOnce() + UnwindSafe) {
    let _exclusive = THREAD_TESTS.lock().unwrap_or_else(PoisonError::into_inner);
    let result = panic::catch_unwind(test);
    assert_no_live_threads();
    if let Err(failure) = result {
        panic::resume_unwind(failure);
    }
}

pub fn assert_no_live_threads() {
    let deadline = Instant::now() + Duration::from_secs(2);
    while live_threads() != 0 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(live_threads(), 0, "database workers are still running");
}
