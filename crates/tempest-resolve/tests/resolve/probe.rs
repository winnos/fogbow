use super::{Project, assert_not_found};
use tempest_resolve::{Resolution, Via};

#[test]
fn extension_is_appended_in_order() {
    let project = Project::trusted();
    project.file(
        "tsconfig.json",
        r#"{"compilerOptions":{"paths":{"alias":["src/item.part"]}}}"#,
    );
    project.file("src/item.part.js", "");
    project.file("src/item.part.d.ts", "");
    project.file("src/item.part.tsx", "");
    let first = project.file("src/item.part.ts", "");
    assert_eq!(project.resolve("alias").unwrap().path, first);
    let exact = project.file("src/item.part", "");
    assert_eq!(project.resolve("alias").unwrap().path, exact);
}

#[test]
fn directory_resolves_to_its_index_file() {
    let project = Project::trusted();
    project.file(
        "tsconfig.json",
        r#"{"compilerOptions":{"paths":{"alias":["src/feature"]}}}"#,
    );
    project.file("src/feature/index.js", "");
    let path = project.file("src/feature/index.ts", "");
    assert_eq!(project.resolve("alias").unwrap().path, path);
}

#[test]
fn js_specifier_resolves_to_the_ts_source() {
    let project = Project::trusted();
    project.file("tsconfig.json", r#"{"compilerOptions":{"baseUrl":"src"}}"#);
    let ts = project.file("src/feature.ts", "");
    assert_eq!(project.resolve("feature.js").unwrap().path, ts);
    let js = project.file("src/feature.js", "");
    assert_eq!(project.resolve("feature.js").unwrap().path, js);
}

#[test]
fn missing_target_is_not_found() {
    let project = Project::trusted();
    project.file(
        "tsconfig.json",
        r#"{"compilerOptions":{"paths":{"alias":["missing"]}}}"#,
    );
    project.file("node_modules/package/index.js", "");
    assert_not_found(project.resolve("alias"));
    assert_not_found(project.resolve("package"));
}

#[test]
fn relative_specifier_is_not_found() {
    let project = Project::trusted();
    project.file(
        "tsconfig.json",
        r#"{"compilerOptions":{"baseUrl":"src","paths":{"./feature":["src/feature"]}}}"#,
    );
    project.file("src/feature.ts", "");
    assert_not_found(project.resolve("./feature"));
}

#[test]
fn tsconfig_paths_take_precedence_over_a_bundler_alias() {
    let project = Project::trusted();
    let config = project.file(
        "tsconfig.json",
        r#"{"compilerOptions":{"baseUrl":"src","paths":{"alias":["tsconfig-target"]}}}"#,
    );
    let vite = project.file(
        "vite.config.js",
        "export default { resolve: { alias: { alias: './src/vite-target' } } };",
    );
    let webpack = project.file(
        "src/webpack.config.js",
        "module.exports = { resolve: { alias: { alias: './webpack-target' } } };",
    );
    let vite_path = project.file("src/vite-target.ts", "");
    let webpack_path = project.file("src/webpack-target.ts", "");
    let base_path = project.file("src/alias.ts", "");
    let path = project.file("src/tsconfig-target.ts", "");
    assert_eq!(
        project.resolve("alias").unwrap(),
        Resolution {
            path: path.clone(),
            via: Via::TsconfigPaths {
                config: config.clone(),
            },
        }
    );
    std::fs::remove_file(path).unwrap();
    assert_eq!(
        project.resolve("alias").unwrap(),
        Resolution {
            path: vite_path.clone(),
            via: Via::BundlerAlias { config: vite },
        }
    );
    std::fs::remove_file(vite_path).unwrap();
    assert_eq!(
        project.resolve("alias").unwrap(),
        Resolution {
            path: webpack_path.clone(),
            via: Via::BundlerAlias { config: webpack },
        }
    );
    std::fs::remove_file(webpack_path).unwrap();
    assert_eq!(
        project.resolve("alias").unwrap(),
        Resolution {
            path: base_path,
            via: Via::BaseUrl { config },
        }
    );
}

#[cfg(unix)]
#[test]
fn relative_probe_matches_the_alias_probe_for_each_specifier_form() {
    use tempest_resolve::{ResolveRequest, probe_relative, resolve};

    let project = Project::trusted();
    project.file(
        "tsconfig.json",
        r#"{"compilerOptions":{"paths":{"@bare":["src/bare"],"@folder":["src/folder"],"@mapped":["src/mapped.js"]}}}"#,
    );
    project.file("src/bare.js", "");
    let bare = project.file("src/bare.ts", "");
    project.file("src/folder/index.js", "");
    let index = project.file("src/folder/index.ts", "");
    let mapped = project.file("src/mapped.ts", "");
    for (alias, relative, expected) in [
        ("@bare", "./bare", &bare),
        ("@folder", "./folder", &index),
        ("@mapped", "./mapped.js", &mapped),
    ] {
        assert_eq!(&project.resolve(alias).unwrap().path, expected, "{alias}");
        assert_eq!(
            probe_relative(&project.importer, relative).as_ref(),
            Some(expected),
            "{relative}"
        );
    }
    assert_eq!(
        probe_relative(&project.importer, "../src/bare"),
        Some(bare.clone())
    );
    assert_eq!(
        probe_relative(&index.with_file_name("sibling.ts"), "."),
        Some(index.clone())
    );
    assert_eq!(probe_relative(&project.importer, "./missing"), None);
    assert_eq!(probe_relative(&project.importer, "bare"), None);

    let link = project.root.parent().unwrap().join("linked");
    std::os::unix::fs::symlink(&project.root, &link).unwrap();
    let importer = link.join("src/main.ts");
    for (alias, relative, expected) in [
        ("@bare", "./bare", &bare),
        ("@folder", "./folder", &index),
        ("@mapped", "./mapped.js", &mapped),
    ] {
        let aliased = resolve(
            &ResolveRequest {
                project_root: &link,
                importer: &importer,
                specifier: alias,
            },
            &project.trust,
        )
        .unwrap();
        assert_eq!(&aliased.path, expected, "{alias} through the link");
        assert_eq!(
            probe_relative(&importer, relative).as_ref(),
            Some(expected),
            "{relative} through the link"
        );
    }
}
