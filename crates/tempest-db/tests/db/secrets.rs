use std::{fs, path::Path};

use sha2::{Digest, Sha256};
use tempest_db::{Credentials, EngineKind, Error, Gate, PrivateStore, SafeMode, Secret, Sources};

use crate::support::{Project, source};

#[test]
fn legacy_credentials_require_confirmation_before_admission() {
    let project = Project::new();
    project.trust();
    let config = source(EngineKind::Postgres);
    Sources::new(project.root.path())
        .save(project.app_support.path(), "one", &config)
        .unwrap();
    let store = PrivateStore::new(project.root.path(), project.app_support.path()).unwrap();
    fs::create_dir_all(store.path().parent().unwrap()).unwrap();
    fs::write(store.path(), br#"{"one":{"user":"reader"}}"#).unwrap();
    let gate = Gate::new(project.app_support.path(), SafeMode::default());
    assert!(matches!(
        gate.admit(project.root.path(), "one"),
        Err(Error::CredentialsEndpointChanged)
    ));
    let credentials = store.load("one").unwrap();
    assert_eq!(credentials.user.as_deref(), Some("reader"));
    store.save("one", &config, &credentials).unwrap();
    assert_eq!(
        gate.admit(project.root.path(), "one")
            .unwrap()
            .credentials(),
        &credentials
    );
}

#[test]
fn password_round_trips_through_the_private_store() {
    let project = Project::new();
    let store = PrivateStore::new(project.root.path(), project.app_support.path()).unwrap();
    assert_eq!(store.load("absent").unwrap(), Credentials::default());
    let credentials = project.credentials();
    store
        .save("one", &source(EngineKind::Postgres), &credentials)
        .unwrap();
    store
        .save(
            "two",
            &source(EngineKind::Postgres),
            &Credentials::default(),
        )
        .unwrap();
    let reopened = PrivateStore::new(project.root.path(), project.app_support.path()).unwrap();
    assert!(reopened.load("one").unwrap().password == credentials.password);
    assert_eq!(reopened.load("one").unwrap().user, credentials.user);
}

fn key(path: &Path) -> String {
    format!(
        "{:x}",
        Sha256::digest(path.canonicalize().unwrap().as_os_str().as_encoded_bytes())
    )
}

#[test]
fn the_private_file_path_is_app_support_db_key() {
    let project = Project::new();
    let git = project.root.path().join(".git");
    fs::create_dir(&git).unwrap();
    let store = PrivateStore::new(project.root.path(), project.app_support.path()).unwrap();
    let expected = project
        .app_support
        .path()
        .join("db")
        .join(key(&git))
        .join("data-sources.private.json");
    store
        .save("one", &source(EngineKind::Postgres), &project.credentials())
        .unwrap();
    assert_eq!(store.path(), expected);
    assert!(expected.is_file());
}

#[test]
fn worktrees_of_one_repository_share_a_private_store() {
    let project = Project::new();
    let git = project.root.path().join(".git");
    let git_dir = git.join("worktrees/linked");
    fs::create_dir_all(&git_dir).unwrap();
    fs::write(git_dir.join("commondir"), "../..\n").unwrap();

    let worktree = tempfile::tempdir().unwrap();
    fs::write(
        worktree.path().join(".git"),
        format!("gitdir: {}\n", git_dir.display()),
    )
    .unwrap();
    let main = PrivateStore::new(project.root.path(), project.app_support.path()).unwrap();
    let linked = PrivateStore::new(worktree.path(), project.app_support.path()).unwrap();
    let credentials = project.credentials();
    main.save("source", &source(EngineKind::Postgres), &credentials)
        .unwrap();
    assert_eq!(main.path(), linked.path());
    assert!(linked.load("source").unwrap().password == credentials.password);
}

#[test]
fn falls_back_to_the_project_root_outside_a_repository() {
    let project = Project::new();
    let store = PrivateStore::new(project.root.path(), project.app_support.path()).unwrap();
    assert_eq!(
        store.path().parent().unwrap().file_name().unwrap(),
        key(project.root.path()).as_str()
    );
}

#[test]
#[cfg(unix)]
fn the_private_file_is_owner_only_even_when_replacing_a_looser_file() {
    use std::os::unix::fs::PermissionsExt;

    let project = Project::new();
    let store = PrivateStore::new(project.root.path(), project.app_support.path()).unwrap();
    store
        .save(
            "one",
            &source(EngineKind::Postgres),
            &Credentials::default(),
        )
        .unwrap();
    let parent = store.path().parent().unwrap();
    assert_eq!(
        fs::metadata(parent).unwrap().permissions().mode() & 0o777,
        0o700
    );
    fs::set_permissions(store.path(), fs::Permissions::from_mode(0o644)).unwrap();
    let old_link = parent.join("old-private.json");
    fs::hard_link(store.path(), &old_link).unwrap();
    store
        .save("one", &source(EngineKind::Postgres), &project.credentials())
        .unwrap();
    assert_eq!(
        fs::metadata(store.path()).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(
        !fs::read_to_string(old_link)
            .unwrap()
            .contains(&project.marker())
    );
}

#[test]
fn a_private_user_overrides_the_shared_user() {
    let project = Project::new();
    let store = PrivateStore::new(project.root.path(), project.app_support.path()).unwrap();
    store
        .save("one", &source(EngineKind::Postgres), &project.credentials())
        .unwrap();
    let loaded = store.load("one").unwrap();
    let mut config = source(EngineKind::Postgres);
    config.user = Some("shared-reader".into());
    assert_eq!(loaded.user_for(&config), Some("private-reader"));
    assert_eq!(
        Credentials::default().user_for(&config),
        Some("shared-reader")
    );
}

#[test]
fn a_malformed_private_file_error_never_shows_its_contents() {
    let project = Project::new();
    let store = PrivateStore::new(project.root.path(), project.app_support.path()).unwrap();
    fs::create_dir_all(store.path().parent().unwrap()).unwrap();
    let marker = project.marker();
    fs::write(
        store.path(),
        serde_json::to_vec(&serde_json::json!({"one": marker})).unwrap(),
    )
    .unwrap();
    let error = store.load("one").unwrap_err();
    assert!(!format!("{error} {error:?}").contains(&marker));
    assert!(matches!(
        error,
        Error::PrivateJson {
            line: 1,
            column: 1..
        }
    ));
    assert!(
        store
            .save(
                "one",
                &source(EngineKind::Postgres),
                &Credentials {
                    password: Some(Secret::new(marker)),
                    user: None
                }
            )
            .is_err()
    );
}

#[test]
fn invalid_utf8_in_commondir_is_an_invalid_git_marker() {
    let project = Project::new();
    let git_dir = project.root.path().join("git-dir");
    fs::create_dir(&git_dir).unwrap();
    fs::write(project.root.path().join(".git"), "gitdir: git-dir\n").unwrap();
    fs::write(git_dir.join("commondir"), [0xff]).unwrap();

    assert!(matches!(
        PrivateStore::new(project.root.path(), project.app_support.path()),
        Err(Error::InvalidGitMarker)
    ));
}
