use std::{fs, io, path::Path};

use tempest_db::{
    EngineKind, Error, Gate, PrivateStore, QueryError, SafeMode, Service, Sources, Tls,
};
use tempest_project::TrustStore;

use crate::support::{Project, seed_sqlite, source, with_thread_check};

fn contains_marker(directory: &Path, marker: &str) -> bool {
    fs::read_dir(directory).unwrap().any(|entry| {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            contains_marker(&entry.path(), marker)
        } else {
            fs::read_to_string(entry.path()).unwrap().contains(marker)
        }
    })
}

#[test]
fn the_password_never_reaches_the_project_tree() {
    let project = Project::new();
    Sources::new(project.root.path())
        .save(
            project.app_support.path(),
            "one",
            &source(EngineKind::Postgres),
        )
        .unwrap();
    let private = PrivateStore::new(project.root.path(), project.app_support.path()).unwrap();
    private
        .save("one", &source(EngineKind::Postgres), &project.credentials())
        .unwrap();
    let marker = project.marker();

    assert!(!contains_marker(project.root.path(), &marker));
    assert!(
        fs::read_to_string(private.path())
            .unwrap()
            .contains(&marker)
    );

    let inside = PrivateStore::new(project.root.path(), project.root.path()).unwrap();
    assert!(matches!(
        inside.save("one", &source(EngineKind::Postgres), &project.credentials()),
        Err(Error::PrivateStoreInProject)
    ));
    assert!(!contains_marker(project.root.path(), &marker));
}

#[test]
fn debug_and_display_never_show_the_password() {
    let project = Project::new();
    let sources = Sources::new(project.root.path());
    let private = PrivateStore::new(project.root.path(), project.app_support.path()).unwrap();
    private
        .save("one", &source(EngineKind::Postgres), &project.credentials())
        .unwrap();
    let credentials = private.load("one").unwrap();
    let marker = project.marker();
    let password = credentials.password.as_ref().unwrap();
    assert!(format!("{password:?}") == "***");
    let config = source(EngineKind::Postgres);
    sources
        .save(project.app_support.path(), "one", &config)
        .unwrap();
    TrustStore::load(project.app_support.path())
        .trust(project.root.path())
        .unwrap();
    let safe_mode = SafeMode::default();
    let gate = Gate::new(project.app_support.path(), safe_mode.clone());
    let admission = gate.admit(project.root.path(), "one").unwrap();
    assert!(admission.credentials().password == credentials.password);
    let configs = format!(
        "{config:?} {:?} {:?} {sources:?} {private:?} {credentials:?} {password:?} {gate:?} {safe_mode:?} {admission:?}",
        EngineKind::Postgres,
        Tls::Require,
    );
    assert!(!configs.contains(&marker));

    let config = source(EngineKind::Mysql);
    sources
        .save(project.app_support.path(), "one", &config)
        .unwrap();
    assert!(matches!(
        gate.admit(project.root.path(), "one"),
        Err(Error::CredentialsEndpointChanged)
    ));
    private.save("one", &config, &credentials).unwrap();
    let admission = gate.admit(project.root.path(), "one").unwrap();
    assert!(admission.credentials().password == credentials.password);
    assert!(!format!("{config:?} {admission:?}").contains(&marker));

    with_thread_check(|| {
        let path = project.root.path().join("sample.sqlite");
        seed_sqlite(&path);
        let mut config = source(EngineKind::Sqlite);
        config.path = Some(path);
        sources
            .save(project.app_support.path(), "one", &config)
            .unwrap();
        private.save("one", &config, &credentials).unwrap();
        let service = Service::new(project.app_support.path(), safe_mode).unwrap();
        let session = service.open(project.root.path(), "one").unwrap();
        let console = session.console();
        let sql = format!("SELECT 1; SELECT * FROM \"{marker}\";");
        let run = console.start(&sql);
        assert!(!format!("{service:?} {session:?} {console:?} {run:?}").contains(&marker));
        let outcome = run.finish().unwrap();
        assert!(matches!(
            outcome.statements[1].status,
            tempest_db::StatementStatus::Failed(_)
        ));
        assert!(!format!("{outcome:?}").contains(&marker));
    });

    for error in [
        Error::Io(io::Error::other("unavailable")),
        Error::SharedJson { line: 1, column: 2 },
        Error::PrivateJson { line: 1, column: 2 },
        Error::InvalidGitMarker,
        Error::PrivateStoreInProject,
        Error::SafeMode,
        Error::Untrusted,
        Error::UnknownSource,
        Error::CredentialsEndpointChanged,
        Error::Unsupported,
        Error::MissingSqlitePath,
        Error::SqliteOpen,
        Error::SqliteClose,
        Error::PostgresConnect(None),
        Error::PostgresConnect(Some(*b"28P01")),
        Error::MysqlConnect(None),
        Error::MysqlConnect(Some(1045)),
        Error::Query(QueryError::Mysql(Some(1045))),
        Error::Query(QueryError::Postgres(Some(*b"28P01"))),
        Error::Query(QueryError::Sqlite(Some(1))),
        Error::SessionClosed,
        Error::SessionThreadPanicked,
    ] {
        assert!(!format!("{error} {error:?}").contains(&marker));
    }
}
#[test]
fn database_sources_do_not_log() {
    use std::process::{Command, Stdio};

    const LOGGING: &str =
        r"(^|[^A-Za-z0-9_])(tracing|log)::|(^|[^A-Za-z0-9_])(println|eprintln|print|eprint|dbg)!";
    let status = Command::new("grep")
        .args(["-rqE", LOGGING, "src"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env("LC_ALL", "C")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("run the database source logging scan");
    assert_eq!(
        status.code(),
        Some(1),
        "database source logging scan must find no logging calls"
    );
}
