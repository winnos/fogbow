use serde_json::json;

use super::*;

#[test]
fn extension_overrides_manifest() {
    let project = Project::new();
    project.write("package.json", r#"{"dependencies":{"react":"*"}}"#);
    for (extension, framework) in [
        ("vue", Framework::Vue),
        ("svelte", Framework::Svelte),
        ("astro", Framework::Astro),
    ] {
        assert_eq!(
            project.resolve(&format!("src/Page.{extension}")),
            Some(Resolved {
                framework,
                source: Source::Extension,
            }),
        );
    }
}

#[test]
fn recognizes_each_package_in_each_dependency_section() {
    let project = Project::new();
    for (package, framework, name) in [
        ("astro", Framework::Astro, "astro"),
        ("@angular/core", Framework::Angular, "angular"),
        ("svelte", Framework::Svelte, "svelte"),
        ("@sveltejs/kit", Framework::Svelte, "svelte"),
        ("vue", Framework::Vue, "vue"),
        ("nuxt", Framework::Vue, "vue"),
        ("react", Framework::React, "react"),
        ("next", Framework::React, "react"),
    ] {
        assert_eq!(framework.name(), name);
        assert_eq!(Framework::from_name(name), Some(framework));
        for section in ["dependencies", "devDependencies", "peerDependencies"] {
            let manifest = project.write(
                "package.json",
                &json!({ section: { package: "*" } }).to_string(),
            );
            assert_eq!(
                project.resolve("src/index.ts"),
                Some(Resolved {
                    framework,
                    source: Source::Manifest(manifest),
                }),
                "{section}.{package}",
            );
        }
    }
    assert_eq!(Framework::from_name("Vue"), None);
}

#[test]
fn manifest_precedence_spans_dependency_sections() {
    let project = Project::new();
    for (first, second, framework) in [
        ("astro", "react", Framework::Astro),
        ("astro", "@angular/core", Framework::Astro),
        ("@angular/core", "svelte", Framework::Angular),
        ("@sveltejs/kit", "vue", Framework::Svelte),
        ("vue", "react", Framework::Vue),
    ] {
        let manifest = project.write(
            "package.json",
            &json!({ "dependencies": { second: "*" }, "peerDependencies": { first: "*" } })
                .to_string(),
        );
        assert_eq!(
            project.resolve("index.ts"),
            Some(Resolved {
                framework,
                source: Source::Manifest(manifest),
            }),
            "{first} before {second}",
        );
    }
}

#[test]
fn tsx_uses_astro_manifest_and_astro_uses_extension() {
    let project = Project::new();
    let manifest = project.write("package.json", r#"{"dependencies":{"astro":"*"}}"#);
    assert_eq!(
        project.resolve("Page.tsx"),
        Some(Resolved {
            framework: Framework::Astro,
            source: Source::Manifest(manifest),
        }),
    );
    assert_eq!(
        project.resolve("Page.astro"),
        Some(Resolved {
            framework: Framework::Astro,
            source: Source::Extension,
        }),
    );
}

#[test]
fn monorepo_files_use_their_nearest_declaring_manifest() {
    let project = Project::new();
    project.write("package.json", r#"{"dependencies":{"astro":"*"}}"#);
    for (package, dependency, framework) in [
        ("apps/web", "react", Framework::React),
        ("apps/admin", "@angular/core", Framework::Angular),
    ] {
        let manifest = project.write(
            &format!("{package}/package.json"),
            &json!({ "dependencies": { dependency: "*" } }).to_string(),
        );
        project.write(
            &format!("{package}/nested/package.json"),
            r#"{"type":"module"}"#,
        );
        assert_eq!(
            project.resolve(&format!("{package}/nested/Page.tsx")),
            Some(Resolved {
                framework,
                source: Source::Manifest(manifest),
            }),
        );
    }
}

#[test]
fn detection_stops_at_the_project_root() {
    let project = Project::new();
    fs::write(
        project.parent().join("package.json"),
        r#"{"dependencies":{"astro":"*"}}"#,
    )
    .unwrap();
    project.write("package.json", r#"{"name":"project"}"#);
    assert_eq!(project.resolve("src/Page.tsx"), None);
}

#[test]
fn rejects_relative_and_outside_paths_before_extension_detection() {
    let project = Project::new();
    let frameworks = project.auto();
    for path in [
        PathBuf::from("Page.vue"),
        project.parent().join("Page.vue"),
        project.root.join("missing/../../Page.vue"),
    ] {
        assert!(matches!(
            frameworks.resolve(&path),
            Err(FrameworksError::OutsideProject),
        ));
    }
}

#[test]
fn resolves_an_unsaved_file() {
    let project = Project::new();
    let manifest = project.write("package.json", r#"{"dependencies":{"react":"*"}}"#);
    let path = project.root.join("new/nested/Page.tsx");
    assert!(!path.exists());
    assert_eq!(
        project.auto().resolve(&path).unwrap(),
        Some(Resolved {
            framework: Framework::React,
            source: Source::Manifest(manifest),
        }),
    );
}

#[cfg(unix)]
#[test]
fn rejects_existing_and_dangling_symlinks_to_outside_paths() {
    let project = Project::new();
    for target in [
        project.parent().to_path_buf(),
        project.parent().join("missing"),
    ] {
        let link = project.root.join("linked");
        std::os::unix::fs::symlink(target, &link).unwrap();
        assert!(matches!(
            project.auto().resolve(&link.join("Page.vue")),
            Err(FrameworksError::OutsideProject),
        ));
        fs::remove_file(link).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn skips_a_manifest_symlink_that_leaves_the_project() {
    let project = Project::new();
    let manifest = project.write("package.json", r#"{"dependencies":{"react":"*"}}"#);
    let outside = project.parent().join("package.json");
    fs::write(&outside, r#"{"dependencies":{"vue":"*"}}"#).unwrap();
    fs::create_dir(project.root.join("app")).unwrap();
    std::os::unix::fs::symlink(outside, project.root.join("app/package.json")).unwrap();
    assert_eq!(
        project.resolve("app/Page.tsx"),
        Some(Resolved {
            framework: Framework::React,
            source: Source::Manifest(manifest),
        }),
    );
}

#[test]
fn skips_oversized_manifests() {
    let project = Project::new();
    let mut contents = String::from(r#"{"dependencies":{"astro":"*"}}"#);
    contents.extend(std::iter::repeat_n(' ', 2 * 1024 * 1024 - contents.len()));
    project.write("package.json", &contents);
    assert_eq!(project.resolve("index.ts"), None);
}

#[test]
fn skips_invalid_json_manifests() {
    let project = Project::new();
    project.write("package.json", r#"{"dependencies":{"astro":"*",}}"#);
    assert_eq!(project.resolve("index.ts"), None);
}

#[test]
fn ignores_non_string_dependency_values() {
    let project = Project::new();
    let manifest = project.write(
        "package.json",
        r#"{"dependencies":{"astro":true,"vue":42,"react":"*"},"devDependencies":{"svelte":null}}"#,
    );
    assert_eq!(
        project.resolve("index.ts"),
        Some(Resolved {
            framework: Framework::React,
            source: Source::Manifest(manifest),
        }),
    );
}
