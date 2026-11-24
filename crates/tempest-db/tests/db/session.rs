use std::net::TcpListener;

use tempest_db::{EngineKind, Error, PageError, SafeMode, Service, Sources, live_threads};
use tempest_project::TrustStore;

use crate::support::{
    Project, assert_no_live_threads, expect_rows, seed_sqlite, source, with_thread_check,
};

const SOURCE_ID: &str = "sample";
const SAMPLE_FILE: &str = "sample.sqlite";

fn configured(path: &str) -> Project {
    let project = Project::new();
    let mut config = source(EngineKind::Sqlite);
    config.path = Some(path.into());
    Sources::new(project.root.path())
        .save(project.app_support.path(), SOURCE_ID, &config)
        .unwrap();
    project
}

fn trust(project: &Project) {
    TrustStore::load(project.app_support.path())
        .trust(project.root.path())
        .unwrap();
}

fn seeded() -> Project {
    let project = configured(SAMPLE_FILE);
    seed_sqlite(&project.root.path().join(SAMPLE_FILE));
    project
}

#[test]
fn opens_a_sqlite_file_through_the_gate() {
    with_thread_check(|| {
        let project = seeded();
        trust(&project);
        let service = Service::new(project.app_support.path(), SafeMode::default()).unwrap();
        let session = service.open(project.root.path(), SOURCE_ID).unwrap();
        assert!(session.is_open());
        assert_eq!(live_threads(), 2);
        session.close().unwrap();
        assert!(!session.is_open());
        assert_eq!(live_threads(), 1);
    });
}

#[test]
fn a_missing_sqlite_file_is_an_error_and_is_not_created() {
    with_thread_check(|| {
        let project = configured(SAMPLE_FILE);
        trust(&project);
        let service = Service::new(project.app_support.path(), SafeMode::default()).unwrap();
        let file = project.root.path().join(SAMPLE_FILE);
        let result = service.open(project.root.path(), SOURCE_ID);
        assert!(!file.exists());
        assert!(matches!(result, Err(Error::SqliteOpen)));
        assert_eq!(live_threads(), 1);
        seed_sqlite(&file);
        assert!(
            service
                .open(project.root.path(), SOURCE_ID)
                .unwrap()
                .is_open()
        );
    });
}

#[test]
fn a_relative_path_resolves_against_the_project_root() {
    with_thread_check(|| {
        let project = configured("data/sample.sqlite");
        trust(&project);
        let path = project.root.path().join("data");
        std::fs::create_dir(&path).unwrap();
        seed_sqlite(&path.join(SAMPLE_FILE));
        let service = Service::new(project.app_support.path(), SafeMode::default()).unwrap();
        assert!(
            service
                .open(project.root.path(), SOURCE_ID)
                .unwrap()
                .is_open()
        );
    });
}

#[test]
fn safe_mode_refuses_a_new_session() {
    with_thread_check(|| {
        let project = seeded();
        trust(&project);
        let safe_mode = SafeMode::default();
        safe_mode.set_enabled(true);
        let service = Service::new(project.app_support.path(), safe_mode.clone()).unwrap();
        assert!(matches!(
            service.open(project.root.path(), SOURCE_ID),
            Err(Error::SafeMode)
        ));
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let sources = Sources::new(project.root.path());
        for (id, engine) in [
            ("postgres", EngineKind::Postgres),
            ("mysql", EngineKind::Mysql),
        ] {
            let mut config = source(engine);
            config.host = Some(address.ip().to_string());
            config.port = Some(address.port());
            sources
                .save(project.app_support.path(), id, &config)
                .unwrap();
            assert!(matches!(
                service.open(project.root.path(), id),
                Err(Error::SafeMode)
            ));
        }
        assert_no_live_threads();
        safe_mode.set_enabled(false);
        assert!(
            service
                .open(project.root.path(), SOURCE_ID)
                .unwrap()
                .is_open()
        );
    });
}

#[test]
fn an_untrusted_project_gets_no_session() {
    with_thread_check(|| {
        let project = seeded();
        let service = Service::new(project.app_support.path(), SafeMode::default()).unwrap();
        assert!(matches!(
            service.open(project.root.path(), SOURCE_ID),
            Err(Error::Untrusted)
        ));
        assert_eq!(live_threads(), 1);
        trust(&project);
        assert!(
            service
                .open(project.root.path(), SOURCE_ID)
                .unwrap()
                .is_open()
        );
    });
}

#[test]
fn turning_safe_mode_on_closes_live_sessions() {
    with_thread_check(|| {
        let project = seeded();
        trust(&project);
        let safe_mode = SafeMode::default();
        let service = Service::new(project.app_support.path(), safe_mode.clone()).unwrap();
        let first = service.open(project.root.path(), SOURCE_ID).unwrap();
        let second = service.open(project.root.path(), SOURCE_ID).unwrap();
        assert!(first.is_open() && second.is_open());
        assert_eq!(live_threads(), 3);
        safe_mode.set_enabled(true);
        assert_no_live_threads();
        assert!(!first.is_open() && !second.is_open());
        assert!(matches!(
            service.open(project.root.path(), SOURCE_ID),
            Err(Error::SafeMode)
        ));
        safe_mode.set_enabled(false);
        let reopened = service.open(project.root.path(), SOURCE_ID).unwrap();
        assert!(reopened.is_open());
        assert!(!first.is_open() && !second.is_open());
        drop(reopened);
        assert_eq!(live_threads(), 1);
    });
}

#[test]
fn dropping_the_service_closes_every_session() {
    with_thread_check(|| {
        let project = seeded();
        trust(&project);
        let service = Service::new(project.app_support.path(), SafeMode::default()).unwrap();
        let first = service.open(project.root.path(), SOURCE_ID).unwrap();
        let second = service.open(project.root.path(), SOURCE_ID).unwrap();
        assert!(first.is_open() && second.is_open());
        assert_eq!(live_threads(), 3);
        drop(service);
        assert_no_live_threads();
        assert!(!first.is_open() && !second.is_open());
    });
}

#[test]
fn safe_mode_closes_sessions_of_every_service_and_their_open_results() {
    with_thread_check(|| {
        let project = seeded();
        trust(&project);
        let safe_mode = SafeMode::default();
        let first = Service::new(project.app_support.path(), safe_mode.clone()).unwrap();
        let second = Service::new(project.app_support.path(), safe_mode.clone()).unwrap();
        let idle = first.open(project.root.path(), SOURCE_ID).unwrap();
        let reading = second.open(project.root.path(), SOURCE_ID).unwrap();
        let console = reading.console();
        let mut run = console.start("SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3;");
        let result = expect_rows(run.next_statement().unwrap().unwrap().status);
        assert_eq!(result.next_page(1).unwrap().rows.len(), 1);
        assert_eq!(live_threads(), 4);

        safe_mode.set_enabled(true);
        assert_no_live_threads();
        assert!(!idle.is_open() && !reading.is_open());
        assert!(matches!(
            result.next_page(1),
            Err(PageError::Session(Error::SafeMode))
        ));
        for service in [&first, &second] {
            assert!(matches!(
                service.open(project.root.path(), SOURCE_ID),
                Err(Error::SafeMode)
            ));
        }
    });
}
