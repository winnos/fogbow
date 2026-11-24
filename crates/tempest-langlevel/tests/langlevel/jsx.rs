use super::*;

#[test]
fn jsx_and_tsx_upgrade_project_and_folder_es5_1() {
    let project = Project::new();
    for (settings, source) in [
        (r#"{"level":"es5.1"}"#, Source::Project),
        (
            r#"{"folders":{"src":"es5.1"}}"#,
            Source::Folder("src".into()),
        ),
    ] {
        project.write_config(settings);
        for file in ["src/component.jsx", "src/component.tsx"] {
            let resolution = project.resolve(file);
            assert_eq!(resolution.configured, Level::Es5_1);
            assert_eq!(resolution.effective, Level::Es6);
            assert!(resolution.jsx_upgraded);
            assert_eq!(resolution.source, source);
        }
    }
}

#[test]
fn other_extensions_keep_es5_1() {
    let project = Project::new();
    project.write_config(r#"{"level":"es5.1"}"#);
    for file in ["component.js", "component.ts", "component.JS"] {
        let resolution = project.resolve(file);
        assert_eq!(resolution.configured, Level::Es5_1);
        assert_eq!(resolution.effective, Level::Es5_1);
        assert!(!resolution.jsx_upgraded);
    }
}

#[test]
fn jsx_keeps_es6_and_latest() {
    let project = Project::new();
    for level in [Level::Es6, Level::Latest] {
        project.write_config(format!(r#"{{"level":"{}"}}"#, level.name()));
        let resolution = project.resolve("component.jsx");
        assert_eq!(resolution.configured, level);
        assert_eq!(resolution.effective, level);
        assert!(!resolution.jsx_upgraded);
    }
}

#[test]
fn caller_can_apply_jsx_detected_in_source() {
    assert_eq!(Level::Es5_1.with_jsx(), (Level::Es6, true));
    assert_eq!(Level::Es6.with_jsx(), (Level::Es6, false));
    assert_eq!(Level::Latest.with_jsx(), (Level::Latest, false));
}

#[test]
fn nearest_folder_decides_whether_jsx_is_upgraded() {
    let project = Project::new();
    project.write_config(r#"{"level":"es5.1","folders":{"web":"es6","web/legacy":"es5.1"}}"#);
    for (file, configured, effective, upgraded, source) in [
        (
            "web/view.jsx",
            Level::Es6,
            Level::Es6,
            false,
            Source::Folder("web".into()),
        ),
        (
            "web/legacy/view.jsx",
            Level::Es5_1,
            Level::Es6,
            true,
            Source::Folder("web/legacy".into()),
        ),
        (
            "web/legacy/view.js",
            Level::Es5_1,
            Level::Es5_1,
            false,
            Source::Folder("web/legacy".into()),
        ),
        ("view.tsx", Level::Es5_1, Level::Es6, true, Source::Project),
    ] {
        let resolution = project.resolve(file);
        assert_eq!(
            resolution,
            Resolution {
                configured,
                effective,
                source,
                jsx_upgraded: upgraded,
            },
            "{file}"
        );
    }
}

#[test]
fn jsx_extensions_upgrade_case_insensitively() {
    let project = Project::new();
    project.write_config(r#"{"level":"es5.1"}"#);
    for file in [
        "component.JSX",
        "component.TSX",
        "component.JsX",
        "component.tSX",
    ] {
        let resolution = project.resolve(file);
        assert_eq!(resolution.configured, Level::Es5_1, "{file}");
        assert_eq!(resolution.effective, Level::Es6, "{file}");
        assert!(resolution.jsx_upgraded, "{file}");
    }
}
