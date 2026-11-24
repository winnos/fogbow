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
fn dollar_suffixed_key_matches_exactly_only() {
    let project = Project::trusted();
    let config = project.file(
        "webpack.config.js",
        "module.exports = { resolve: { alias: { 'pkg$': './src/pkg', 'pkg': './src/fallback' } } };",
    );
    let path = project.file("src/pkg/index.ts", "");
    project.file("src/pkg/item.ts", "");
    let fallback = project.file("src/fallback/item.ts", "");
    assert_eq!(
        project.resolve("pkg").unwrap(),
        Resolution {
            path,
            via: Via::BundlerAlias { config },
        }
    );
    assert_eq!(project.resolve("pkg/item").unwrap().path, fallback);
    assert_not_found(project.resolve("pkg$"));
}

#[test]
fn longest_alias_key_wins() {
    let project = Project::trusted();
    let config = project.file(
        "webpack.config.mjs",
        r#"
        export default { resolve: { alias: {
            '@': './src',
            '@/lib': './other',
        } } };
        "#,
    );
    project.file("src/lib/item.ts", "");
    let path = project.file("other/item.ts", "");
    assert_eq!(
        project.resolve("@/lib/item").unwrap(),
        Resolution {
            path,
            via: Via::BundlerAlias { config },
        }
    );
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
