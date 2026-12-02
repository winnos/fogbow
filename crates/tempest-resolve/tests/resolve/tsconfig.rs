use super::{Project, assert_not_found};
use tempest_resolve::{Resolution, ResolveError, Via};

#[test]
fn solution_flags_use_the_reference_that_includes_the_source() {
    let project = Project::trusted();
    let source = project.file("src/child.ts", "");
    project.file(
        "tsconfig.json",
        r#"{"files":[],"references":[{"path":"./tsconfig.tools.json"},{"path":"./tsconfig.app.json"}]}"#,
    );
    project.file(
        "tsconfig.tools.json",
        r#"{"include":["tools/**/*.ts"],"compilerOptions":{"noImplicitOverride":false}}"#,
    );
    project.file(
        "tsconfig.app.json",
        r#"{"include":["src/**/*.ts"],"compilerOptions":{"noImplicitOverride":true}}"#,
    );
    assert_eq!(
        tempest_resolve::compiler_options(&project.root, &source, true).no_implicit_override,
        Some(true)
    );
}

#[test]
fn solution_root_paths_do_not_hide_the_referenced_project_flags() {
    let project = Project::trusted();
    let source = project.file("src/child.ts", "");
    project.file(
        "tsconfig.json",
        r#"{"files":[],"compilerOptions":{"paths":{"@/*":["src/*"]}},"references":[{"path":"./tsconfig.app.json"}]}"#,
    );
    project.file(
        "tsconfig.app.json",
        r#"{"files":["src/child.ts"],"compilerOptions":{"noImplicitOverride":true}}"#,
    );
    assert_eq!(
        tempest_resolve::compiler_options(&project.root, &source, true).no_implicit_override,
        Some(true)
    );
}

#[test]
fn solution_reference_contributes_override_option_without_resolution_rules() {
    let project = Project::trusted();
    project.file(
        "tsconfig.json",
        r#"{"files":[],"references":[{"path":"./tsconfig.app.json"}]}"#,
    );
    project.file(
        "tsconfig.app.json",
        r#"{"compilerOptions":{"noImplicitOverride":true}}"#,
    );
    let source = project.file("src/child.ts", "class Child extends Base {}");
    assert_eq!(
        tempest_resolve::compiler_options(&project.root, &source, true).no_implicit_override,
        Some(true)
    );
}

#[test]
fn paths_wildcard_maps_to_a_file_under_base_url() {
    let project = Project::trusted();
    let config = project.file(
        "tsconfig.json",
        r#"{"compilerOptions":{"baseUrl":"src","paths":{"@/*.js":["models/*"]}}}"#,
    );
    let path = project.file("src/models/user.ts", "");
    assert_eq!(
        project.resolve("@/user.js").unwrap(),
        Resolution {
            path,
            via: Via::TsconfigPaths { config },
        }
    );
}

#[test]
fn exact_paths_entry_wins_over_a_wildcard() {
    let project = Project::trusted();
    project.file(
        "tsconfig.json",
        r#"{"compilerOptions":{"paths":{"@/*":["wild/*"],"@/x":["exact"]}}}"#,
    );
    project.file("wild/x.ts", "");
    let exact = project.file("exact.ts", "");
    assert_eq!(project.resolve("@/x").unwrap().path, exact);
}

#[test]
fn longest_prefix_pattern_wins() {
    let project = Project::trusted();
    project.file(
        "tsconfig.json",
        r#"{"compilerOptions":{"paths":{"@/*":["wild/*"],"@/lib/*":["lib/*"]}}}"#,
    );
    project.file("wild/lib/x.ts", "");
    let specific = project.file("lib/x.ts", "");
    assert_eq!(project.resolve("@/lib/x").unwrap().path, specific);
}

#[test]
fn second_target_is_used_when_the_first_does_not_exist() {
    let project = Project::trusted();
    project.file(
        "tsconfig.json",
        r#"{"compilerOptions":{"paths":{"@/*":["missing/*","src/*","later/*"]}}}"#,
    );
    let second = project.file("src/x.ts", "");
    project.file("later/x.ts", "");
    assert_eq!(project.resolve("@/x").unwrap().path, second);
}

#[test]
fn paths_without_base_url_resolve_from_the_config_directory() {
    let project = Project::trusted();
    project.file("tsconfig.json", r#"{"extends":"./config/base.json"}"#);
    project.file(
        "config/base.json",
        r#"{"compilerOptions":{"paths":{"@/*":["models/*"]}}}"#,
    );
    let path = project.file("config/models/user.ts", "");
    project.file("models/user.ts", "");
    assert_eq!(project.resolve("@/user").unwrap().path, path);
}

#[test]
fn base_url_alone_resolves_a_bare_specifier() {
    let project = Project::trusted();
    let config = project.file("tsconfig.json", r#"{"compilerOptions":{"baseUrl":"src"}}"#);
    let path = project.file("src/user.ts", "");
    assert_eq!(
        project.resolve("user").unwrap(),
        Resolution {
            path,
            via: Via::BaseUrl { config },
        }
    );
}

#[test]
fn extends_inherits_paths_from_a_relative_parent() {
    let project = Project::trusted();
    project.file("tsconfig.json", r#"{"extends":"./config/base"}"#);
    let config = project.file(
        "config/base.json",
        r#"{"compilerOptions":{"paths":{"@/*":["../src/*"]}}}"#,
    );
    let path = project.file("src/x.ts", "");
    assert_eq!(
        project.resolve("@/x").unwrap(),
        Resolution {
            path,
            via: Via::TsconfigPaths { config },
        }
    );
}

#[test]
fn child_paths_replace_the_parent_paths_entirely() {
    let project = Project::trusted();
    project.file(
        "tsconfig.json",
        r#"{"extends":"./base","compilerOptions":{"paths":{"child":["src/child"]}}}"#,
    );
    project.file(
        "base.json",
        r#"{"compilerOptions":{"paths":{"parent":["src/parent"]}}}"#,
    );
    project.file("src/parent.ts", "");
    let child = project.file("src/child.ts", "");
    assert_not_found(project.resolve("parent"));
    assert_eq!(project.resolve("child").unwrap().path, child);
}

#[test]
fn base_url_is_relative_to_the_config_that_defines_it() {
    let project = Project::trusted();
    project.file(
        "tsconfig.json",
        r#"{"extends":"./config/base","compilerOptions":{"paths":{"@/*":["models/*"]}}}"#,
    );
    let config = project.file(
        "config/base.json",
        r#"{"compilerOptions":{"baseUrl":"assets"}}"#,
    );
    let path = project.file("config/assets/models/user.ts", "");
    project.file("assets/models/user.ts", "");
    assert_eq!(project.resolve("@/user").unwrap().path, path);
    assert_eq!(
        project.resolve("models/user").unwrap(),
        Resolution {
            path,
            via: Via::BaseUrl { config },
        }
    );
}

#[test]
fn extends_array_lets_later_entries_win() {
    let project = Project::trusted();
    project.file(
        "tsconfig.json",
        r#"{"extends":["./first","./second"],"compilerOptions":{"baseUrl":"src"}}"#,
    );
    project.file(
        "first.json",
        r#"{"compilerOptions":{"paths":{"alias":["first"]}}}"#,
    );
    let config = project.file(
        "second.json",
        r#"{"compilerOptions":{"baseUrl":".","paths":{"alias":["second"]}}}"#,
    );
    project.file("src/first.ts", "");
    project.file("second.ts", "");
    let path = project.file("src/second.ts", "");
    assert_eq!(
        project.resolve("alias").unwrap(),
        Resolution {
            path,
            via: Via::TsconfigPaths { config },
        }
    );
}

#[test]
fn extends_from_a_node_modules_package_is_followed() {
    let project = Project::trusted();
    let cases = [
        ("default-config", "default-config/tsconfig.json"),
        ("manifest-config", "manifest-config/configs/base.json"),
        ("@scope/exact/base", "@scope/exact/base"),
        ("@scope/suffixed/base", "@scope/suffixed/base.json"),
    ];
    project.file(
        "node_modules/manifest-config/package.json",
        r#"{"tsconfig":"configs/base.json"}"#,
    );
    project.file("node_modules/manifest-config/tsconfig.json", "{ invalid");
    project.file("node_modules/@scope/exact/base.json", "{ invalid");
    let path = project.file("src/x.ts", "");
    for (specifier, config) in cases {
        let config = project.file(
            &format!("node_modules/{config}"),
            r#"{"compilerOptions":{"paths":{"alias":["x"]}}}"#,
        );
        // The inherited paths resolve from the child's baseUrl when it defines one.
        project.file(
            "src/tsconfig.json",
            &format!(r#"{{"extends":"{specifier}","compilerOptions":{{"baseUrl":"."}}}}"#),
        );
        assert_eq!(
            project.resolve("alias").unwrap(),
            Resolution {
                path: path.clone(),
                via: Via::TsconfigPaths { config },
            },
        );
    }
}

#[test]
fn extends_cycle_terminates() {
    let project = Project::trusted();
    project.file("tsconfig.json", r#"{"extends":"./base"}"#);
    project.file(
        "base.json",
        r#"{"extends":"./tsconfig","compilerOptions":{"paths":{"alias":["src/x"]}}}"#,
    );
    let path = project.file("src/x.ts", "");
    assert_eq!(project.resolve("alias").unwrap().path, path);
    assert_not_found(project.resolve("missing"));
}

#[test]
fn jsconfig_is_used_when_there_is_no_tsconfig() {
    let project = Project::trusted();
    let config = project.file("jsconfig.json", r#"{"compilerOptions":{"baseUrl":"src"}}"#);
    let path = project.file("src/user.js", "");
    assert_eq!(
        project.resolve("user").unwrap(),
        Resolution {
            path,
            via: Via::BaseUrl { config },
        }
    );
}

#[test]
fn nearest_config_to_the_importer_is_used() {
    let project = Project::trusted();
    project.file(
        "tsconfig.json",
        r#"{"compilerOptions":{"baseUrl":"outer"}}"#,
    );
    project.file("outer/x.ts", "");
    project.file("src/jsconfig.json", "{ invalid");
    let config = project.file(
        "src/tsconfig.json",
        r#"{"compilerOptions":{"baseUrl":"."}}"#,
    );
    let path = project.file("src/x.ts", "");
    assert_eq!(
        project.resolve("x").unwrap(),
        Resolution {
            path,
            via: Via::BaseUrl { config },
        }
    );
}

#[test]
fn tsconfig_with_comments_and_trailing_commas_parses() {
    let project = Project::trusted();
    project.file(
        "tsconfig.json",
        r#"{
           // Local compiler configuration
           "compilerOptions": {
             "paths": { "alias": ["./src/x",], },
           },
        }"#,
    );
    let path = project.file("src/x.ts", "");
    assert_eq!(project.resolve("alias").unwrap().path, path);
}

#[test]
fn malformed_tsconfig_reports_file_line_and_column() {
    let project = Project::trusted();
    let path = project.file("tsconfig.json", "{\n  \"compilerOptions\": @\n}");
    let ResolveError::Config(error) = project.resolve("x").unwrap_err() else {
        panic!("expected a JSONC error");
    };
    assert_eq!(error.file, path.to_str().unwrap());
    assert_eq!((error.line, error.column), (2, 22));
}

#[test]
fn solution_style_tsconfig_follows_references_to_tsconfig_app_json() {
    let project = Project::trusted();
    project.file(
        "tsconfig.json",
        r#"{"files":[],"references":[{"path":"./tools"},{"path":"./tsconfig.app.json"},{"path":"./unused.json"}]}"#,
    );
    let tools = project.file("tools/tsconfig.json", r#"{"compilerOptions":{}}"#);
    let config = project.file(
        "tsconfig.app.json",
        r#"{"include":["elsewhere"],"compilerOptions":{"paths":{"@/*":["src/*"]}}}"#,
    );
    project.file("unused.json", "{ invalid");
    let path = project.file("src/x.ts", "");
    assert_eq!(
        project.resolve("@/x").unwrap(),
        Resolution {
            path: path.clone(),
            via: Via::TsconfigPaths { config },
        }
    );
    project.file(
        "tools/tsconfig.json",
        r#"{"compilerOptions":{"paths":{"@/*":["../src/*"]}}}"#,
    );
    assert_eq!(
        project.resolve("@/x").unwrap(),
        Resolution {
            path,
            via: Via::TsconfigPaths { config: tools },
        }
    );
}

#[test]
fn reference_outside_the_root_is_not_read() {
    let project = Project::trusted();
    let outside = project.file("../outside.json", "{ invalid");
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside, project.root.join("linked.json")).unwrap();
    #[cfg(not(unix))]
    drop(outside);
    project.file(
        "tsconfig.json",
        r#"{"references":[{"path":"../outside.json"},{"path":"./linked.json"}]}"#,
    );
    assert_not_found(project.resolve("x"));
}
