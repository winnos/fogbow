use std::fs;

use tempest_db::{EngineKind, Error, Sources, Tls};

use crate::support::source;

#[test]
fn sources_round_trip_through_the_shared_file() {
    let root = tempfile::tempdir().unwrap();
    let sources = Sources::new(root.path());
    let mut sqlite = source(EngineKind::Sqlite);
    sqlite.path = Some("sample.sqlite".into());
    let mut postgres = source(EngineKind::Postgres);
    postgres.host = Some("db.example.test".into());
    postgres.port = Some(5433);
    postgres.database = Some("sample".into());
    postgres.user = Some("reader".into());
    let mut mysql = source(EngineKind::Mysql);
    mysql.host = Some("localhost".into());
    mysql.tls = Some(Tls::Require);
    sources.save("local", &sqlite).unwrap();
    sources.save("server", &postgres).unwrap();
    sources.save("mysql", &mysql).unwrap();

    let bytes = fs::read(root.path().join(".tempest/data-sources.json")).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["local"]["path"], "sample.sqlite");
    assert_eq!(json["server"]["engine"], "postgres");
    assert_eq!(json["mysql"]["tls"], "require");
    let loaded = Sources::new(root.path()).load().unwrap();
    assert_eq!(loaded["local"], sqlite);
    assert_eq!(loaded["server"], postgres);
    assert_eq!(loaded["mysql"], mysql);
    assert_eq!(loaded["server"].effective_tls(), Tls::Require);
    assert_eq!(loaded["mysql"].effective_tls(), Tls::Require);

    mysql.tls = None;
    for host in ["127.0.0.1", "::1", "localhost"] {
        mysql.host = Some(host.into());
        assert_eq!(mysql.effective_tls(), Tls::Disable);
    }
    postgres.tls = Some(Tls::Disable);
    assert_eq!(postgres.effective_tls(), Tls::Disable);
}

#[test]
fn a_missing_shared_file_is_an_empty_list() {
    let root = tempfile::tempdir().unwrap();
    assert!(Sources::new(root.path()).load().unwrap().is_empty());
    assert!(!root.path().join(".tempest").exists());
}

#[test]
fn a_password_key_in_the_shared_file_is_a_load_error() {
    assert_invalid_shared(r#"{"local":{"name":"Sample","engine":"sqlite","password":null}}"#);
}

#[test]
fn an_unknown_engine_is_a_load_error() {
    assert_invalid_shared(r#"{"local":{"name":"Sample","engine":"unknown"}}"#);
}

fn assert_invalid_shared(json: &str) {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join(".tempest");
    fs::create_dir(&directory).unwrap();
    fs::write(directory.join("data-sources.json"), json).unwrap();
    assert!(matches!(
        Sources::new(root.path()).load(),
        Err(Error::SharedJson { .. })
    ));
}

#[test]
fn saving_replaces_the_file_atomically_and_keeps_other_sources() {
    let root = tempfile::tempdir().unwrap();
    let sources = Sources::new(root.path());
    let mut local = source(EngineKind::Sqlite);
    let other = source(EngineKind::Postgres);
    sources.save("local", &local).unwrap();
    sources.save("other", &other).unwrap();

    let path = root.path().join(".tempest/data-sources.json");
    let old_link = root.path().join("old-sources.json");
    let old_contents = fs::read(&path).unwrap();
    fs::hard_link(&path, &old_link).unwrap();
    local.name = "Updated".into();
    sources.save("local", &local).unwrap();

    assert!(fs::read(&old_link).unwrap() == old_contents);
    let updated = sources.load().unwrap();
    assert_eq!(updated.len(), 2);
    assert_eq!(updated["local"], local);
    assert_eq!(updated["other"], other);
}
