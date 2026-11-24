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
