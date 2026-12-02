use std::fs;
use tempest_format::stylelint_config;

#[test]
fn stylelint_finds_each_configuration_name_at_the_project_root() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let file = root.join("src/deep/example.less");
    for name in [
        ".stylelintrc",
        ".stylelintrc.json",
        ".stylelintrc.yaml",
        ".stylelintrc.yml",
        ".stylelintrc.js",
        ".stylelintrc.ts",
        ".stylelintrc.cjs",
        ".stylelintrc.mjs",
        "stylelint.config.js",
        "stylelint.config.ts",
        "stylelint.config.cjs",
        "stylelint.config.mjs",
        "stylelint.config.mts",
        "stylelint.config.cts",
    ] {
        let config = root.join(name);
        fs::write(&config, "{}").unwrap();
        assert_eq!(stylelint_config(&root, &file), Some(config.clone()));
        fs::remove_file(config).unwrap();
    }
    assert_eq!(stylelint_config(&root, &file), None);
}

#[test]
fn stylelint_uses_the_nearest_config_and_stops_at_the_project_root() {
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().canonicalize().unwrap();
    let root = parent.join("project");
    let nested = root.join("pkg");
    fs::create_dir_all(&nested).unwrap();
    let file = nested.join("src/example.scss");
    let manifest = nested.join("package.json");
    fs::write(&manifest, r#"{"name":"pkg"}"#).unwrap();
    fs::write(parent.join(".stylelintrc"), "{}").unwrap();
    assert_eq!(stylelint_config(&root, &file), None);
    let top = root.join("stylelint.config.cjs");
    fs::write(&top, "module.exports = {};").unwrap();
    assert_eq!(stylelint_config(&root, &file), Some(top));
    fs::write(&manifest, r#"{"stylelint":{"rules":{}}}"#).unwrap();
    assert_eq!(stylelint_config(&root, &file), Some(manifest));
    assert_eq!(stylelint_config(&root, &parent.join("outside.css")), None);
}
