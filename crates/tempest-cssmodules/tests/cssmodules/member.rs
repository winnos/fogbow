use std::fs;
use std::path::Path;

use tempest_cssmodules::{Dialect, MemberQuery, member_at};
use tempfile::TempDir;

fn query(root: &Path, file: &str, marked: &str) -> Option<MemberQuery> {
    let offset = marked.find('|').expect("cursor marker");
    let source = marked.replacen('|', "", 1);
    member_at(root, &root.join(file), &source, offset)
}

#[test]
fn finds_default_and_namespace_imports_with_dialects() {
    let project = TempDir::new().unwrap();
    for (clause, specifier, dialect) in [
        ("styles", "./a.module.css", Dialect::Css),
        ("* as styles", "./a.module.scss", Dialect::Scss),
        ("styles", "./a.module.less", Dialect::Less),
        ("styles, { named }", "./a.module.css", Dialect::Css),
        ("styles", r"./a\u002emodule.css", Dialect::Css),
    ] {
        let source = format!("import {clause} from \"{specifier}\"; styles.foo|;");
        let import = query(project.path(), "main.ts", &source).unwrap().import;
        assert_eq!(import.binding, "styles");
        assert_eq!(import.specifier, specifier.replace(r"\u002e", "."));
        assert_eq!(import.dialect, dialect);
    }
}

#[test]
fn ignores_type_and_non_module_imports() {
    let project = TempDir::new().unwrap();
    for source in [
        "import type styles from './a.module.css'; styles.|",
        "import styles from './a.css'; styles.|",
        "import { styles } from './a.module.css'; styles.|",
        "import './a.module.css'; styles.|",
    ] {
        assert!(
            query(project.path(), "main.ts", source).is_none(),
            "{source}"
        );
    }
}

#[test]
fn resolves_relative_paths_even_for_files_that_do_not_exist() {
    let project = TempDir::new().unwrap();
    let root = project.path();
    fs::create_dir(root.join("styles")).unwrap();
    fs::write(root.join("styles/existing.module.css"), ".a {}").unwrap();
    for name in ["existing.module.css", "unsaved.module.scss"] {
        let source = format!("import s from '../styles/{name}'; s.|");
        let import = query(root, "src/main.ts", &source).unwrap().import;
        assert_eq!(
            import.path,
            Some(root.canonicalize().unwrap().join("styles").join(name))
        );
    }
}

#[test]
fn leaves_unresolved_aliases_and_refuses_escaping_paths() {
    let project = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let root = project.path();
    let specifiers = ["@/a.module.css", "../a.module.css"];
    for specifier in specifiers {
        let source = format!("import s from '{specifier}'; s.|");
        let import = query(root, "main.ts", &source).unwrap().import;
        assert_eq!(import.specifier, specifier);
        assert_eq!(import.path, None, "{specifier}");
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let existing = outside.path().join("a.module.css");
        fs::write(&existing, ".external {}").unwrap();
        symlink(outside.path(), root.join("external")).unwrap();
        symlink(existing, root.join("link.module.css")).unwrap();
        symlink("../missing", root.join("dangling.module.css")).unwrap();
        symlink("unsaved.module.css", root.join("in-root.module.css")).unwrap();

        for specifier in [
            "./external/a.module.css",
            "./external/unsaved.module.css",
            "./link.module.css",
            "./dangling.module.css",
        ] {
            let source = format!("import s from '{specifier}'; s.|");
            assert_eq!(
                query(root, "main.ts", &source).unwrap().import.path,
                None,
                "{specifier}"
            );
        }

        let source = "import s from './in-root.module.css'; s.|";
        assert_eq!(
            query(root, "main.ts", source).unwrap().import.path,
            Some(root.canonicalize().unwrap().join("unsaved.module.css"))
        );
    }
}

#[test]
fn finds_incomplete_members_at_end_of_file_and_mid_expression() {
    let project = TempDir::new().unwrap();
    for source in [
        "import s from './a.module.css'; s.|",
        "import s from './a.module.css'; f(s.|, 1);",
        "import s from './a.module.css'; s.|\nconst next = true;",
        "import s from './a.module.css'; const value = <p>{s.|}</p>;",
    ] {
        let result =
            query(project.path(), "main.tsx", source).unwrap_or_else(|| panic!("{source}"));
        let offset = source.find('|').unwrap();
        assert_eq!(result.prefix, "", "{source}");
        assert_eq!(result.replace, offset..offset, "{source}");
    }
}

#[test]
fn prefix_ends_at_cursor_and_replacement_covers_the_member() {
    let project = TempDir::new().unwrap();
    for (member, prefix, whole) in [
        ("fo|", "fo", "fo"),
        ("foo|Bar", "foo", "fooBar"),
        ("|fooBar", "", "fooBar"),
        ("café|Name", "café", "caféName"),
    ] {
        let source = format!("import s from './a.module.css'; s.{member};");
        let result = query(project.path(), "main.ts", &source).unwrap();
        assert_eq!(result.prefix, prefix);
        assert_eq!(&source.replace('|', "")[result.replace], whole);
    }
}

#[test]
fn ignores_non_member_contexts_and_invalid_inputs() {
    let project = TempDir::new().unwrap();
    let root = project.path();
    for expression in [
        "// s.|",
        "/* s.| */",
        "'s.|'",
        "`s.|`",
        "`x${`s.fo|o`}`",
        "other.|",
        "other.s.|",
        "s['fo|o']",
        "s./* fo|o */",
        "/s.fo|o/",
    ] {
        let source = format!("import s from './a.module.css'; {expression}");
        assert!(query(root, "main.ts", &source).is_none(), "{source}");
    }
    let source = "import s from './a.module.css'; s.café";
    let end = source.len();
    assert!(member_at(root, &root.join("main.ts"), source, end - 1).is_none());
    assert!(member_at(root, &root.join("main.ts"), source, end + 1).is_none());
    assert!(member_at(root, Path::new("main.ts"), source, end).is_none());
    assert!(member_at(root, &root.join("main.vue"), source, end).is_none());
}

#[test]
fn resolves_the_right_binding_across_js_and_ts_extensions() {
    let project = TempDir::new().unwrap();
    let imports = "import a from './a.module.css'; import * as b from './b.module.less';";
    for extension in ["js", "jsx", "mjs", "ts", "tsx"] {
        let file = format!("main.{extension}");
        for (binding, dialect) in [("a", Dialect::Css), ("b", Dialect::Less)] {
            let source = format!("{imports} {binding}.item|;");
            let result = query(project.path(), &file, &source).unwrap();
            assert_eq!(result.import.binding, binding);
            assert_eq!(result.import.dialect, dialect);
        }
    }
}

#[test]
fn finds_an_incomplete_member_initializer_before_a_semicolon() {
    let project = TempDir::new().unwrap();
    for file in ["main.js", "main.ts", "main.tsx"] {
        for expression in ["const value = s.|;", "value = s.|;"] {
            let source = format!("import s from './a.module.css'; {expression}");
            let result = query(project.path(), file, &source)
                .unwrap_or_else(|| panic!("{file}: {expression}"));
            let offset = source.find('|').unwrap();
            assert_eq!(result.prefix, "", "{file}: {expression}");
            assert_eq!(result.replace, offset..offset, "{file}: {expression}");
        }
    }
}

#[test]
fn finds_members_inside_template_substitutions() {
    let project = TempDir::new().unwrap();
    for expression in ["`x${s.fo|o}`", "<p className={`${s.fo|o}`} />"] {
        let source = format!("import s from './a.module.css'; {expression}");
        let result =
            query(project.path(), "main.tsx", &source).unwrap_or_else(|| panic!("{source}"));
        assert_eq!(result.prefix, "fo");
        assert_eq!(&source.replace('|', "")[result.replace], "foo");
    }
}
