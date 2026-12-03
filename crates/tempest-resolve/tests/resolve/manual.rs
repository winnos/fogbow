use std::{fs, path::Path};

use super::Project;
use tempest_resolve::{ResolveError, load_table, manual_config, write_manual_config};

#[test]
fn manual_config_replaces_the_search() {
    let project = Project::trusted();
    project.file(
        "vite.config.ts",
        "export default {resolve:{alias:{'@':'./src'}}};",
    );
    project.file(
        "tsconfig.json",
        r##"{"compilerOptions":{"paths":{"#main":["src/main.ts"]}}}"##,
    );
    project.file(
        "configs/custom.ts",
        "export default {resolve:{alias:{'@manual':'../src'}}};",
    );
    write_manual_config(
        &project.root,
        &project.trust,
        Some(Path::new("configs/custom.ts")),
    )
    .unwrap();
    assert_eq!(
        project.resolve("@manual/main").unwrap().path,
        project.importer
    );
    assert_eq!(project.resolve("#main").unwrap().path, project.importer);
    assert!(project.resolve("@/main").is_err());
}

#[test]
fn manual_webpack_name_uses_webpack_rules() {
    let project = Project::trusted();
    project.file(
        "my-webpack.cjs",
        "module.exports={resolve:{alias:{'Only$':'./src/main'}}};",
    );
    write_manual_config(
        &project.root,
        &project.trust,
        Some(Path::new("my-webpack.cjs")),
    )
    .unwrap();
    assert_eq!(project.resolve("Only").unwrap().path, project.importer);
    assert!(project.resolve("Only/main").is_err());
}

#[test]
fn a_missing_manual_file_is_an_error_naming_the_path() {
    let project = Project::trusted();
    project.file(
        ".tempest/resolve.json",
        r#"{"bundlerConfig":"config/missing.ts"}"#,
    );
    let error = project.resolve("@/main").unwrap_err().to_string();
    assert!(error.contains("config/missing.ts"));
    assert!(!error.contains(project.root.to_str().unwrap()));
}

#[cfg(unix)]
#[test]
fn a_manual_path_outside_the_root_is_refused() {
    let project = Project::trusted();
    let outside = project._directory.path().join("outside.ts");
    fs::write(&outside, "").unwrap();
    std::os::unix::fs::symlink(outside, project.root.join("external.ts")).unwrap();
    assert!(
        write_manual_config(
            &project.root,
            &project.trust,
            Some(Path::new("external.ts"))
        )
        .is_err()
    );
    assert!(!project.root.join(".tempest/resolve.json").exists());
}

#[test]
fn unknown_keys_in_resolve_json_are_rejected() {
    let project = Project::trusted();
    project.file(".tempest/resolve.json", r#"{"bundlerConfigs": []}"#);
    assert!(
        matches!(project.resolve("name"), Err(ResolveError::Config(error)) if error.file == ".tempest/resolve.json")
    );
}

#[test]
fn writing_keeps_comments_and_removing_the_key_restores_automatic() {
    let project = Project::trusted();
    let settings = project.file(
        ".tempest/resolve.json",
        "{\n  // selection\n  \"bundlerConfig\": \"old.ts\" /* note */, // trailing\n}\n",
    );
    project.file("new.ts", "export default {};");
    write_manual_config(&project.root, &project.trust, Some(Path::new("new.ts"))).unwrap();
    assert_eq!(
        fs::read_to_string(&settings).unwrap(),
        "{\n  // selection\n  \"bundlerConfig\": \"new.ts\" /* note */, // trailing\n}\n"
    );
    write_manual_config(&project.root, &project.trust, None).unwrap();
    let source = fs::read_to_string(settings).unwrap();
    assert!(
        source.contains("// selection")
            && source.contains("/* note */")
            && source.contains("// trailing")
    );
    assert!(!source.contains("bundlerConfig"));
    assert!(
        manual_config(&project.root, &project.trust)
            .unwrap()
            .relative
            .is_none()
    );
}

#[cfg(unix)]
#[test]
fn a_manual_path_is_accepted_under_a_symlinked_root() {
    let project = Project::trusted();
    let link = project._directory.path().join("link");
    std::os::unix::fs::symlink(&project.root, &link).unwrap();
    project.file(
        "vite.selected.ts",
        "export default {resolve:{alias:{'@':'./src'}}};",
    );
    write_manual_config(&link, &project.trust, Some(Path::new("vite.selected.ts"))).unwrap();
    let config = manual_config(&link, &project.trust).unwrap();
    assert_eq!(
        config.relative.as_deref(),
        Some(Path::new("vite.selected.ts"))
    );
    let table = load_table(&link, &link.join("src"), &project.trust).unwrap();
    assert_eq!(table.resolve("@/main").unwrap().path, project.importer);
}

#[test]
fn a_manual_config_without_a_script_extension_is_read_statically() {
    let project = Project::trusted();
    project.file(
        "workspace-webpack",
        "require('node:fs').writeFileSync(__dirname + '/executed', 'yes');\n\
         module.exports = {resolve:{alias:{'Only$':'./src/main'}}};",
    );
    write_manual_config(
        &project.root,
        &project.trust,
        Some(Path::new("workspace-webpack")),
    )
    .unwrap();
    assert_eq!(project.resolve("Only").unwrap().path, project.importer);
    assert!(!project.root.join("executed").exists());
}
