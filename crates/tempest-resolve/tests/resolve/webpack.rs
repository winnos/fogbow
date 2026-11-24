use super::{Project, assert_not_found};
use tempest_resolve::{Resolution, Via};

#[test]
fn module_exports_alias_is_read() {
    let project = Project::trusted();
    let config = project.file(
        "webpack.config.cjs",
        "module.exports = { resolve: { alias: { '@': './src' } } };",
    );
    let path = project.file("src/item.ts", "");
    assert_eq!(
        project.resolve("@/item").unwrap(),
        Resolution {
            path,
            via: Via::BundlerAlias { config },
        }
    );
}

#[test]
fn exact_alias_matches_only_the_whole_specifier() {
    let project = Project::trusted();
    let path = project.file("src/pkg/index.ts", "");
    project.file("src/pkg/item.ts", "");
    let fallback = project.file("src/fallback/item.ts", "");
    for aliases in [
        "{ 'pkg$': './src/pkg', 'pkg': './src/fallback' }",
        "[{ name: 'pkg', alias: './src/pkg', onlyModule: true }, { name: 'pkg', alias: './src/fallback' }]",
    ] {
        let config = project.file(
            "webpack.config.js",
            &format!("module.exports = {{ resolve: {{ alias: {aliases} }} }};"),
        );
        assert_eq!(
            project.resolve("pkg").unwrap(),
            Resolution {
                path: path.clone(),
                via: Via::BundlerAlias { config },
            }
        );
        assert_eq!(project.resolve("pkg/item").unwrap().path, fallback);
        assert_not_found(project.resolve("pkg$"));
    }
}

#[test]
fn alias_declaration_order_applies_to_webpack_objects_and_lists() {
    let project = Project::trusted();
    let path = project.file("src/lib/item.ts", "");
    project.file("other/item.ts", "");
    project.file("other/missing.ts", "");
    for aliases in [
        "{ '@': './src', '@/lib': './other' }",
        "[{ name: '@', alias: './src' }, { name: '@/lib', alias: './other' }]",
    ] {
        let config = project.file(
            "webpack.config.mjs",
            &format!("export default {{ resolve: {{ alias: {aliases} }} }};"),
        );
        assert_eq!(
            project.resolve("@/lib/item").unwrap(),
            Resolution {
                path: path.clone(),
                via: Via::BundlerAlias { config },
            },
            "{aliases}"
        );
        assert_not_found(project.resolve("@/lib/missing"));
    }
}

#[test]
fn webpack_config_ts_is_read() {
    let project = Project::trusted();
    let config = project.file(
        "webpack.config.ts",
        r#"
        import type { Configuration } from 'webpack';
        export default (): Configuration => ({
            resolve: { alias: { '@': './src' } },
        });
        "#,
    );
    let path = project.file("src/item.ts", "");
    assert_eq!(
        project.resolve("@/item").unwrap(),
        Resolution {
            path,
            via: Via::BundlerAlias { config },
        }
    );
}
