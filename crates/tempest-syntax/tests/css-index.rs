use std::{path::Path, path::PathBuf};
use tempest_syntax::css_index::{Kind::*, import_candidates, reference_at, stylesheet};

#[test]
fn definitions_and_references_cover_the_stylesheet_dialects() {
    use tempest_syntax::css_index::Kind;
    for (path, source, definitions, references) in [
        (
            "theme.css",
            ":root { --tone: red; } .card:hover { color: var(--tone); }",
            &[(CustomProperty, "--tone"), (Class, "card")][..],
            &[
                (".card", Class, "card"),
                ("--tone);", CustomProperty, "--tone"),
            ][..],
        ),
        (
            "theme.scss",
            "$tone: red; @mixin ring { color: $tone; } %base {} .card { @include ring; @extend %base; }",
            &[
                (ScssVariable, "$tone"),
                (ScssMixin, "ring"),
                (ScssPlaceholder, "%base"),
                (Class, "card"),
            ][..],
            &[
                ("$tone; }", ScssVariable, "$tone"),
                ("ring;", ScssMixin, "ring"),
                ("%base;", ScssPlaceholder, "%base"),
            ][..],
        ),
        (
            "theme.less",
            "@tone: red; .ring() { color: @tone; } .card { .ring(); }",
            &[
                (LessVariable, "@tone"),
                (LessMixin, ".ring"),
                (LessMixin, ".card"),
                (Class, "card"),
            ][..],
            &[
                ("@tone;", LessVariable, "@tone"),
                (".ring();", LessMixin, ".ring"),
            ][..],
        ),
    ] {
        let path = Path::new(path);
        let sheet = stylesheet(path, source);
        let actual: Vec<(Kind, &str)> = sheet
            .definitions
            .iter()
            .map(|def| (def.name.kind, def.name.text.as_str()))
            .collect();
        assert_eq!(actual, definitions, "{}", path.display());
        for (usage, kind, name) in references {
            let byte = source.find(usage).unwrap() + 1;
            let reference = reference_at(path, source, byte)
                .unwrap_or_else(|| panic!("missing reference: {usage}"));
            assert_eq!(
                (reference.name.kind, reference.name.text.as_str()),
                (*kind, *name)
            );
            assert!(reference.range.contains(&byte));
        }
    }
}

#[test]
fn static_markup_classes_are_scoped_to_the_attribute_and_token() {
    for (path, source) in [
        (
            "index.html",
            "<main class=\"one card\" title=\"another\"></main>",
        ),
        (
            "index.tsx",
            "const x = <main className={'one card'} title=\"another\" />;",
        ),
        (
            "index.jsx",
            "const x = <main className=\"one card\" title=\"another\" />;",
        ),
        (
            "template.tsx",
            "const x = <main className={`one card`} title=\"another\" />;",
        ),
    ] {
        let path = Path::new(path);
        let reference = reference_at(path, source, source.find("card").unwrap() + 1).unwrap();
        assert_eq!(
            (reference.name.kind, reference.name.text.as_str()),
            (Class, "card")
        );
        assert!(reference_at(path, source, source.find("another").unwrap()).is_none());
    }
    for source in [
        "const x = <main className={'card' + suffix} />;",
        "const x = <main className={`card ${suffix}`} />;",
    ] {
        assert!(
            reference_at(Path::new("index.tsx"), source, source.find("card").unwrap()).is_none()
        );
    }
}

#[test]
fn imports_support_sass_partials_indexes_and_css_urls() {
    for (path, source, imports) in [
        (
            "theme.scss",
            "@use \"tokens\" as *; @forward \"components\"; @import \"legacy.css\";",
            &["tokens", "components", "legacy.css"][..],
        ),
        (
            "theme.css",
            "@import url(\"base.css\") print;",
            &["base.css"][..],
        ),
        ("theme.less", "@import \"colors\";", &["colors"][..]),
    ] {
        assert_eq!(
            stylesheet(Path::new(path), source)
                .imports
                .into_iter()
                .map(|import| import.specifier)
                .collect::<Vec<_>>(),
            imports,
            "{path}"
        );
    }
    let importer = Path::new("styles/views/app.scss");
    assert_eq!(
        import_candidates(importer, "../tokens"),
        [
            "styles/_tokens.scss",
            "styles/tokens.scss",
            "styles/tokens/_index.scss",
            "styles/tokens/index.scss",
            "styles/tokens.css"
        ]
        .map(PathBuf::from)
    );
    for remote in [
        "pkg:package",
        "https://example.org/app.css",
        "~/package",
        "../../../outside",
    ] {
        assert!(import_candidates(importer, remote).is_empty(), "{remote}");
    }
}

#[test]
fn scss_error_recovery_preserves_module_references() {
    let source =
        "@use \"my-tokens\" as alias; .card { @include alias.ring(red); color: my-tokens.$tone; }";
    for (text, kind, name) in [
        ("ring", ScssMixin, "ring"),
        ("$tone", ScssVariable, "$tone"),
    ] {
        let byte = source.find(text).unwrap() + 1;
        let reference = reference_at(Path::new("theme.scss"), source, byte).unwrap();
        assert_eq!(
            (reference.name.kind, reference.name.text.as_str()),
            (kind, name)
        );
    }
}
