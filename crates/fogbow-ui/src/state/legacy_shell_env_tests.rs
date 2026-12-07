use super::path_command;
use std::path::Path;

#[test]
fn legacy_env_interactive_shell_exports_both_probe_flags() {
    let home = tempfile::tempdir().unwrap();
    let spec = path_command(Path::new("/bin/sh"), home.path());
    let expected: [(std::ffi::OsString, std::ffi::OsString); 2] = [
        ("FOGBOW_RESOLVING_ENVIRONMENT".into(), "1".into()),
        ("TEMPEST_RESOLVING_ENVIRONMENT".into(), "1".into()),
    ];
    assert_eq!(spec.env, expected);
}
