use std::{fs, io, path::Path};

use tempest_db::{EngineKind, Error, PrivateStore, Sources, Tls};

use crate::support::{Project, source};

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
        .save("one", &source(EngineKind::Postgres))
        .unwrap();
    let private = PrivateStore::new(project.root.path(), project.app_support.path()).unwrap();
    private.save("one", &project.credentials()).unwrap();
    let marker = project.marker();

    assert!(!contains_marker(project.root.path(), &marker));
    assert!(
        fs::read_to_string(private.path())
            .unwrap()
            .contains(&marker)
    );

    let inside = PrivateStore::new(project.root.path(), project.root.path()).unwrap();
    assert!(matches!(
        inside.save("one", &project.credentials()),
        Err(Error::PrivateStoreInProject)
    ));
    assert!(!contains_marker(project.root.path(), &marker));
}

#[test]
fn debug_and_display_never_show_the_password() {
    let project = Project::new();
    let sources = Sources::new(project.root.path());
    let private = PrivateStore::new(project.root.path(), project.app_support.path()).unwrap();
    private.save("one", &project.credentials()).unwrap();
    let credentials = private.load("one").unwrap();
    let marker = project.marker();
    let password = credentials.password.as_ref().unwrap();
    assert!(format!("{password:?}") == "***");
    let config = source(EngineKind::Postgres);
    let configs = format!(
        "{config:?} {:?} {:?} {sources:?} {private:?} {credentials:?} {password:?}",
        EngineKind::Postgres,
        Tls::Require,
    );
    assert!(!configs.contains(&marker));

    for error in [
        Error::Io(io::Error::other("unavailable")),
        Error::SharedJson { line: 1, column: 2 },
        Error::PrivateJson { line: 1, column: 2 },
        Error::InvalidGitMarker,
        Error::PrivateStoreInProject,
    ] {
        assert!(!format!("{error} {error:?}").contains(&marker));
    }
}
