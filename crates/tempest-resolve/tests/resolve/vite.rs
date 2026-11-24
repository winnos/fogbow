use super::{Project, assert_not_found};
use tempest_resolve::{Resolution, ResolveError, Unsupported, Via};

#[test]
fn object_alias_with_string_literal() {
    let project = Project::trusted();
    let config = project.file(
        "vite.config.mjs",
        r#"export default { resolve: { alias: { '@': './src', "caf\u00e9": "./src/caf\u{e9}" } } };"#,
    );
    let path = project.file("src/café.ts", "");
    for specifier in ["@/café", "café"] {
        assert_eq!(
            project.resolve(specifier).unwrap(),
            Resolution {
                path: path.clone(),
                via: Via::BundlerAlias {
                    config: config.clone(),
                },
            }
        );
    }
}

#[test]
fn alias_with_path_resolve_dirname() {
    let project = Project::trusted();
    let config = project.file(
        "src/vite.config.mjs",
        r#"
        import path, { resolve, join as joinPath } from 'node:path';
        export default { resolve: { alias: {
            '@resolve': path.resolve(__dirname, 'unused', '..', 'lib'),
            '@join': path.join(__dirname, '/lib'),
            '@named': resolve(__dirname, 'lib'),
            '@renamed': joinPath(__dirname, 'lib'),
        } } };
        "#,
    );
    let path = project.file("src/lib/item.ts", "");
    for specifier in [
        "@resolve/item",
        "@join/item",
        "@named/item",
        "@renamed/item",
    ] {
        assert_eq!(
            project.resolve(specifier).unwrap(),
            Resolution {
                path: path.clone(),
                via: Via::BundlerAlias {
                    config: config.clone(),
                },
            }
        );
    }
}

#[test]
fn alias_with_file_url_to_path() {
    let project = Project::trusted();
    let config = project.file(
        "vite.config.mts",
        r#"
        import { fileURLToPath } from 'node:url';
        export default defineConfig({
            resolve: { alias: { '@': fileURLToPath(new URL('./src/my%20lib', import.meta.url)) } },
        });
        "#,
    );
    let path = project.file("src/my lib/item.ts", "");
    assert_eq!(
        project.resolve("@/item").unwrap(),
        Resolution {
            path,
            via: Via::BundlerAlias { config },
        }
    );
}

#[test]
fn alias_with_dirname_template_literal() {
    let project = Project::trusted();
    let config = project.file(
        "vite.config.js",
        r#"export default { resolve: { alias: { '@': `${__dirname}/src` } } };"#,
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
fn array_alias_with_find_and_replacement() {
    let project = Project::trusted();
    let config = project.file(
        "vite.config.js",
        r#"
        export default {
            resolve: { alias: [{ replacement: './src', 'find': '@' }] },
        };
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

#[test]
fn define_config_with_arrow_function_is_read() {
    let project = Project::trusted();
    let path = project.file("src/item.ts", "");
    for config_source in [
        "export default defineConfig(() => ({ resolve: { alias: { '@': './src' } } }));",
        "export default defineConfig(() => { return { resolve: { alias: { '@': './src' } } }; });",
        "export default () => ({ resolve: { alias: { '@': './src' } } });",
        "export default function config() { return { resolve: { alias: { '@': './src' } } }; }",
        "export default defineConfig(function () {
            const computed = './unused';
            return { resolve: { alias: { '@': './src', computed } } };
        });",
    ] {
        let config = project.file("vite.config.js", config_source);
        assert_eq!(
            project.resolve("@/item").unwrap(),
            Resolution {
                path: path.clone(),
                via: Via::BundlerAlias { config },
            },
            "{config_source}"
        );
    }
}

#[test]
fn typescript_config_is_parsed() {
    let project = Project::trusted();
    let config = project.file(
        "vite.config.ts",
        r#"
        import type { UserConfig } from 'vite';
        export default defineConfig((): UserConfig => ({
            resolve: { alias: { '@': './src' } },
        }));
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

#[test]
fn key_with_trailing_slash_matches_by_prefix() {
    let project = Project::trusted();
    let config = project.file(
        "vite.config.js",
        "export default { resolve: { alias: { '@/': './src/', 'prefix/': './src/prefix-' } } };",
    );
    let path = project.file("src/item.ts", "");
    assert_eq!(
        project.resolve("@/item").unwrap(),
        Resolution {
            path,
            via: Via::BundlerAlias {
                config: config.clone(),
            },
        }
    );
    let path = project.file("src/prefix-item.ts", "");
    assert_eq!(
        project.resolve("prefix/item").unwrap(),
        Resolution {
            path,
            via: Via::BundlerAlias { config },
        }
    );
}

#[test]
fn key_does_not_match_a_longer_package_name() {
    let project = Project::trusted();
    project.file(
        "vite.config.js",
        "export default { resolve: { alias: { '@': './src' } } };",
    );
    let path = project.file("src/scope/pkg.ts", "");
    assert_not_found(project.resolve("@scope/pkg"));
    assert_eq!(project.resolve("@/scope/pkg").unwrap().path, path);
}

#[test]
fn computed_alias_is_reported_unsupported_not_guessed() {
    let project = Project::trusted();
    let source = r#"
        import { resolve } from './local';
        const dir = './src';
        export default { resolve: { alias: {
            'café': dir,
            dir,
            call: resolve(__dirname, './src'),
            concat: './' + 'src',
            template: `${dir}/src`,
            valid: './src',
        } } };
    "#;
    let config = project.file("vite.config.js", source);
    let path = project.file("src/item.ts", "");
    assert_eq!(
        project.resolve("valid/item").unwrap(),
        Resolution {
            path,
            via: Via::BundlerAlias {
                config: config.clone(),
            },
        }
    );
    let Err(ResolveError::NotFound { unsupported }) = project.resolve("café/item") else {
        panic!("computed alias was resolved");
    };
    assert_unsupported(
        &config,
        source,
        &unsupported,
        &[
            (Some("café"), "'café': dir"),
            (Some("dir"), "dir"),
            (Some("call"), "call: resolve(__dirname, './src')"),
            (Some("concat"), "concat: './' + 'src'"),
            (Some("template"), "template: `${dir}/src`"),
        ],
    );
    let shorthand_start = source.find("            dir,").unwrap() + 12;
    assert_eq!(unsupported[1].range, shorthand_start..shorthand_start + 3);
}

#[test]
fn spread_and_regex_find_are_reported_unsupported() {
    let project = Project::trusted();
    let source = r#"
        export default defineConfig({
            resolve: { alias: [
                ...aliases,
                { find: /^@/, replacement: './src' },
                { find: 'also', ...unknown, replacement: './src' },
            ] },
        });
    "#;
    let config = project.file("vite.config.js", source);
    project.file("src/item.ts", "");
    let Err(ResolveError::NotFound { unsupported }) = project.resolve("@/item") else {
        panic!("computed alias was resolved");
    };
    assert_unsupported(
        &config,
        source,
        &unsupported,
        &[
            (None, "...aliases"),
            (None, "{ find: /^@/, replacement: './src' }"),
            (
                Some("also"),
                "{ find: 'also', ...unknown, replacement: './src' }",
            ),
        ],
    );
}

fn assert_unsupported(
    config: &std::path::Path,
    source: &str,
    unsupported: &[Unsupported],
    expected: &[(Option<&str>, &str)],
) {
    assert_eq!(unsupported.len(), expected.len(), "{unsupported:?}");
    for (entry, &(key, text)) in unsupported.iter().zip(expected) {
        assert_eq!(entry.config, config);
        assert_eq!(entry.key.as_deref(), key);
        assert_eq!(&source[entry.range.clone()], text);
    }
}

#[test]
fn slash_prefixed_alias_uses_the_config_directory_when_not_absolute() {
    let project = Project::trusted();
    let absolute = project.file("absolute/util.ts", "");
    let config = project.file(
        "src/vite.config.js",
        &format!(
            "export default {{ resolve: {{ alias: {{ '@': '/src', 'absolute': '{}' }} }} }};",
            absolute.parent().unwrap().display(),
        ),
    );
    let relative = project.file("src/src/util.ts", "");
    for (specifier, path) in [("@/util", relative), ("absolute/util", absolute)] {
        assert_eq!(
            project.resolve(specifier).unwrap(),
            Resolution {
                path,
                via: Via::BundlerAlias {
                    config: config.clone(),
                },
            }
        );
    }
}

#[test]
fn alias_declaration_order_applies_to_vite_objects_and_lists() {
    let project = Project::trusted();
    let path = project.file("src/lib/item.ts", "");
    project.file("other/item.ts", "");
    project.file("other/missing.ts", "");
    for aliases in [
        "{ '@': './unused', '@/lib': './other', '@': './src' }",
        "[{ find: '@', replacement: './src' }, { find: '@/lib', replacement: './other' }]",
    ] {
        let config = project.file(
            "vite.config.js",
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
fn alias_spreads_prevent_guessing_a_resolution() {
    let project = Project::trusted();
    project.file("src/util.ts", "");
    project.file("other/util.ts", "");
    for (body, spread) in [
        (
            "{ resolve: { alias: { '@': './src' } }, ...{ resolve: { alias: { '@': './other' } } } }",
            "...{ resolve: { alias: { '@': './other' } } }",
        ),
        (
            "{ resolve: { ...options, alias: { '@': './src' } } }",
            "...options",
        ),
        (
            "{ resolve: { alias: { '@': './src', ...{ '@': './other' } } } }",
            "...{ '@': './other' }",
        ),
        (
            "{ resolve: { alias: [...aliases, { find: '@', replacement: './src' }] } }",
            "...aliases",
        ),
        (
            "{ resolve: { alias: [{ find: 'other', ...entry, replacement: './other' }, { find: '@', replacement: './src' }] } }",
            "{ find: 'other', ...entry, replacement: './other' }",
        ),
    ] {
        let source = format!("export default {body};");
        let config = project.file("vite.config.js", &source);
        let result = project.resolve("@/util");
        let Err(ResolveError::NotFound { unsupported }) = result else {
            panic!("ambiguous alias returned {result:?} for {source}");
        };
        assert_eq!(unsupported.len(), 1, "{source}");
        assert_eq!(unsupported[0].config, config);
        assert_eq!(&source[unsupported[0].range.clone()], spread);
    }
}
