use std::fs;

use tempest_db::{EngineKind, Error, Gate, SafeMode, Sources};
use tempest_project::TrustStore;

use crate::support::{Project, source};

fn configured() -> (Project, SafeMode, Gate) {
    let project = Project::new();
    Sources::new(project.root.path())
        .save(
            project.app_support.path(),
            "one",
            &source(EngineKind::Sqlite),
        )
        .unwrap();
    let safe_mode = SafeMode::default();
    let gate = Gate::new(project.app_support.path(), safe_mode.clone());
    (project, safe_mode, gate)
}

fn trust(project: &Project) {
    TrustStore::load(project.app_support.path())
        .trust(project.root.path())
        .unwrap();
}

#[test]
fn safe_mode_refuses_every_engine() {
    let (project, safe_mode, gate) = configured();
    trust(&project);
    for engine in [EngineKind::Sqlite, EngineKind::Postgres, EngineKind::Mysql] {
        Sources::new(project.root.path())
            .save(project.app_support.path(), "one", &source(engine))
            .unwrap();
        safe_mode.set_enabled(false);
        assert_eq!(
            gate.admit(project.root.path(), "one")
                .unwrap()
                .source()
                .engine,
            engine
        );
        safe_mode.set_enabled(true);
        assert!(matches!(
            gate.admit(project.root.path(), "one"),
            Err(Error::SafeMode)
        ));
    }
}

#[test]
fn an_untrusted_project_is_refused() {
    let (project, _, gate) = configured();
    assert!(matches!(
        gate.admit(project.root.path(), "one"),
        Err(Error::Untrusted)
    ));
    trust(&project);
    assert!(gate.admit(project.root.path(), "one").is_ok());
}

#[test]
fn safe_mode_is_checked_before_trust() {
    let (project, safe_mode, gate) = configured();
    safe_mode.set_enabled(true);
    assert!(matches!(
        gate.admit(project.root.path(), "one"),
        Err(Error::SafeMode)
    ));
    safe_mode.set_enabled(false);
    assert!(matches!(
        gate.admit(project.root.path(), "one"),
        Err(Error::Untrusted)
    ));
    trust(&project);
    assert!(gate.admit(project.root.path(), "one").is_ok());
}

#[test]
fn trust_granted_after_the_gate_was_built_admits() {
    let (project, _, gate) = configured();
    assert!(matches!(
        gate.admit(project.root.path(), "one"),
        Err(Error::Untrusted)
    ));
    trust(&project);
    assert!(gate.admit(project.root.path(), "one").is_ok());
}

#[test]
fn trust_revoked_after_the_gate_was_built_refuses() {
    let (project, _, gate) = configured();
    trust(&project);
    assert!(gate.admit(project.root.path(), "one").is_ok());
    fs::write(project.app_support.path().join("trust.json"), b"[]").unwrap();
    assert!(matches!(
        gate.admit(project.root.path(), "one"),
        Err(Error::Untrusted)
    ));
}

#[test]
fn a_corrupt_trust_file_refuses() {
    let (project, _, gate) = configured();
    trust(&project);
    assert!(gate.admit(project.root.path(), "one").is_ok());
    fs::write(project.app_support.path().join("trust.json"), b"[").unwrap();
    assert!(matches!(
        gate.admit(project.root.path(), "one"),
        Err(Error::Untrusted)
    ));
}

#[test]
fn an_unknown_source_id_is_an_error() {
    let (project, _, gate) = configured();
    trust(&project);
    assert!(gate.admit(project.root.path(), "one").is_ok());
    assert!(matches!(
        gate.admit(project.root.path(), "absent"),
        Err(Error::UnknownSource)
    ));
}
