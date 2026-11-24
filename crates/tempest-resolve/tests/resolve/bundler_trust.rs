use std::{fs, os::unix::fs::PermissionsExt};

use super::Project;
use tempest_resolve::ResolveError;

#[test]
fn untrusted_root_is_refused_before_a_bundler_config_is_read() {
    let project = Project::untrusted();
    project.file("src/item.ts", "");
    for name in ["vite.config.ts", "webpack.config.js"] {
        let config = project.file(
            name,
            "export default { resolve: { alias: { '@': './src' } } };",
        );
        fs::set_permissions(&config, fs::Permissions::from_mode(0o000)).unwrap();
    }
    assert!(matches!(
        project.resolve("@/item"),
        Err(ResolveError::Untrusted)
    ));
}

#[test]
fn bundler_alias_stops_resolving_once_trust_is_revoked() {
    let project = Project::trusted();
    project.file(
        "vite.config.mjs",
        "export default { resolve: { alias: { '@': './src' } } };",
    );
    let path = project.file("src/item.ts", "");
    assert_eq!(project.resolve("@/item").unwrap().path, path);
    fs::remove_file(project.trust.directory().join("trust.json")).unwrap();
    assert!(matches!(
        project.resolve("@/item"),
        Err(ResolveError::Untrusted)
    ));
}
