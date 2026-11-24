use std::fs;

use super::{Project, assert_not_found};
use tempest_resolve::ResolveError;

#[test]
fn untrusted_root_is_refused_before_any_config_is_read() {
    let project = Project::untrusted();
    let config = project.file("tsconfig.json", "{ invalid");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&config, fs::Permissions::from_mode(0o000)).unwrap();
    }
    #[cfg(not(unix))]
    drop(config);
    assert!(matches!(project.resolve("x"), Err(ResolveError::Untrusted)));
}

#[test]
fn trust_is_reloaded_on_every_call() {
    let project = Project::trusted();
    project.file("tsconfig.json", r#"{"compilerOptions":{"baseUrl":"src"}}"#);
    let path = project.file("src/x.ts", "");
    assert_eq!(project.resolve("x").unwrap().path, path);
    fs::remove_file(project.trust.directory().join("trust.json")).unwrap();
    assert!(matches!(project.resolve("x"), Err(ResolveError::Untrusted)));
}

#[test]
fn config_above_the_project_root_is_never_read() {
    let project = Project::trusted();
    project.file("../tsconfig.json", "{ invalid");
    assert_not_found(project.resolve("x"));
}

#[test]
fn importer_outside_the_root_is_refused() {
    let mut project = Project::trusted();
    project.importer = project.file("../outside/main.ts", "");
    project.file("tsconfig.json", "{ invalid");
    project.file("../outside/tsconfig.json", "{ invalid");
    assert_not_found(project.resolve("x"));
}
