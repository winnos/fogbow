use fogbow_process::Spec;

use super::configure_coverage;

#[test]
fn legacy_env_karma_coverage_exports_both_names_and_clears_them_when_disabled() {
    let dir = tempfile::tempdir().unwrap();
    let mut spec = Spec {
        program: dir.path().join("karma"),
        args: vec![],
        cwd: dir.path().to_owned(),
        env: vec![],
        env_remove: vec![],
    };
    let coverage = dir.path().as_os_str().to_owned();
    configure_coverage(&mut spec, Some(dir.path()));
    let expected: [(std::ffi::OsString, std::ffi::OsString); 2] = [
        ("FOGBOW_KARMA_COVERAGE".into(), coverage.clone()),
        ("TEMPEST_KARMA_COVERAGE".into(), coverage),
    ];
    assert_eq!(spec.env, expected);
    assert!(spec.env_remove.is_empty());

    spec.env.clear();
    configure_coverage(&mut spec, None);
    assert!(spec.env.is_empty());
    assert_eq!(
        spec.env_remove,
        [
            std::ffi::OsString::from("FOGBOW_KARMA_COVERAGE"),
            std::ffi::OsString::from("TEMPEST_KARMA_COVERAGE"),
        ]
    );
}
