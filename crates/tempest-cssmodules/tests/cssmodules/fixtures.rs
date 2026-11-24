use std::path::{Path, PathBuf};

use tempest_cssmodules::{ClassMode, ComposesFrom, Convention, CssModule, Dialect, member_at};

use ClassMode::{Global, Local};

const STYLESHEETS: [(&str, &str); 3] = [
    (
        "button.module.css",
        include_str!("../../../../fixtures/css-modules/button.module.css"),
    ),
    (
        "card.module.scss",
        include_str!("../../../../fixtures/css-modules/card.module.scss"),
    ),
    (
        "panel.module.less",
        include_str!("../../../../fixtures/css-modules/panel.module.less"),
    ),
];
const TSX: &str = include_str!("../../../../fixtures/css-modules/Component.tsx");
const JS: &str = include_str!("../../../../fixtures/css-modules/legacy.js");

#[test]
fn each_dialect_matches_its_literal_class_table() {
    type Row = (&'static str, ClassMode, usize, usize);
    let expected: [(&[Row], &str, ComposesFrom); 3] = [
        (
            &[
                ("foo-bar", Local, 0, 0),
                ("host", Global, 4, 8),
                ("button-icon", Local, 4, 15),
                ("focus-ring", Local, 5, 7),
            ],
            "reset",
            ComposesFrom::Global,
        ),
        (
            &[
                ("card", Local, 0, 0),
                ("card-wide", Local, 2, 2),
                ("card--grid", Local, 4, 4),
                ("content", Local, 6, 2),
                ("layout", Global, 8, 8),
                ("header", Local, 8, 24),
            ],
            "surface",
            ComposesFrom::File("./button.module.css".into()),
        ),
        (
            &[
                ("panel", Local, 0, 0),
                ("panel-body", Local, 2, 2),
                ("panel--stacked", Local, 4, 4),
                ("legacy", Global, 7, 8),
                ("foo-bar", Local, 7, 24),
            ],
            "box",
            ComposesFrom::Local,
        ),
    ];
    for ((filename, text), (rows, composed, from)) in STYLESHEETS.into_iter().zip(expected) {
        let dialect = Dialect::from_path(Path::new(filename)).unwrap();
        let module = CssModule::parse(text, dialect);
        let table: Vec<_> = module
            .classes()
            .iter()
            .flat_map(|class| {
                class.locations.iter().map(|location| {
                    (
                        class.name.as_str(),
                        class.mode,
                        location.line,
                        location.column,
                    )
                })
            })
            .collect();
        assert_eq!(table, rows, "{filename}");
        let composition = &module.classes()[0].compositions[0];
        assert_eq!(composition.names, [composed], "{filename}");
        assert_eq!(composition.from, from, "{filename}");
        for &(name, mode, _, _) in rows {
            let has_export = !module.definitions(name, Convention::AsIs).is_empty();
            assert_eq!(has_export, mode == Local, "{filename}: {name}");
        }
    }
}

#[test]
fn tsx_default_import_completes_and_defines_the_css_member() {
    assert_member(
        "Component.tsx",
        TSX,
        "button.module.css",
        Dialect::Css,
        (0, 0),
    );
}

#[test]
fn js_namespace_import_completes_and_defines_the_less_member() {
    assert_member("legacy.js", JS, "panel.module.less", Dialect::Less, (7, 24));
}

fn assert_member(
    importer: &str,
    source: &str,
    filename: &str,
    dialect: Dialect,
    point: (usize, usize),
) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/css-modules")
        .canonicalize()
        .unwrap();
    let offset = source.find("styles.fooBar").unwrap() + "styles.".len();
    let query = member_at(&root, &root.join(importer), source, offset).unwrap();
    assert_eq!(query.import.dialect, dialect);
    let path = query.import.path.unwrap();
    assert_eq!(path, root.join(filename));
    let selected = path.strip_prefix(&root).unwrap();
    let stylesheet = STYLESHEETS
        .iter()
        .find(|(file, _)| selected == Path::new(file))
        .unwrap()
        .1;
    let module = CssModule::parse(stylesheet, query.import.dialect);
    let convention = Convention::default();

    assert_eq!(query.prefix, "");
    let completions = module.completions(convention, &query.prefix);
    let completion = completions
        .iter()
        .find(|item| item.label == "fooBar")
        .unwrap();
    assert_eq!(completion.class, "foo-bar");

    let definitions = module.definitions(&source[query.replace], convention);
    assert_eq!(completion.locations, definitions);
    let [location] = definitions.as_slice() else {
        panic!("expected one definition")
    };
    assert_eq!((location.line, location.column), point);
    assert_eq!(&stylesheet[location.range.clone()], ".foo-bar");
}

#[test]
fn completions_at_styles_dot_follow_each_convention() {
    let stylesheet =
        ".foo-bar {}\n.snake_case {}\n:global(.gone-away) {}\n:local(.kept-local) {}\n";
    let source =
        "import styles from './a.module.css';\nexport const x = <p className={styles.} />;\n";
    let project = tempfile::TempDir::new().unwrap();
    let root = project.path();
    let offset = source.find("styles.}").unwrap() + "styles.".len();
    let query = member_at(root, &root.join("Component.tsx"), source, offset).unwrap();
    assert_eq!(query.prefix, "");
    assert_eq!(query.replace, offset..offset);
    let module = CssModule::parse(stylesheet, query.import.dialect);
    for (convention, labels) in [
        (Convention::AsIs, &["snake_case"][..]),
        (
            Convention::CamelCase,
            &["fooBar", "snake_case", "snakeCase", "keptLocal"][..],
        ),
        (
            Convention::CamelCaseOnly,
            &["fooBar", "snakeCase", "keptLocal"][..],
        ),
        (
            Convention::Dashes,
            &["fooBar", "snake_case", "keptLocal"][..],
        ),
        (
            Convention::DashesOnly,
            &["fooBar", "snake_case", "keptLocal"][..],
        ),
    ] {
        let completions = module.completions(convention, &query.prefix);
        assert_eq!(
            completions
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            labels,
            "{convention:?}"
        );
        for item in &completions {
            assert_eq!(
                item.locations,
                module.definitions(&item.label, convention),
                "{convention:?}: {}",
                item.label
            );
            assert_eq!(
                &stylesheet[item.locations[0].range.clone()],
                format!(".{}", item.class)
            );
        }
        assert!(module.definitions("goneAway", convention).is_empty());
        assert!(module.definitions("gone-away", convention).is_empty());
    }
}

#[test]
fn nested_suffix_members_resolve_to_the_parent_reference() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/css-modules")
        .canonicalize()
        .unwrap();
    for (filename, import, member, token, point) in [
        (
            "card.module.scss",
            "import card from './card.module.scss';",
            "card.cardWide",
            "&-wide",
            (2, 2),
        ),
        (
            "card.module.scss",
            "import card from './card.module.scss';",
            "card.cardGrid",
            "&--grid",
            (4, 4),
        ),
        (
            "panel.module.less",
            "import * as card from './panel.module.less';",
            "card.panelBody",
            "&-body",
            (2, 2),
        ),
    ] {
        let source = format!("{import}\nconsole.log({member});\n");
        let offset = source.find(member).unwrap() + member.len();
        let query = member_at(&root, &root.join("view.tsx"), &source, offset).unwrap();
        let path = query.import.path.unwrap();
        assert_eq!(path, root.join(filename));
        let stylesheet = STYLESHEETS
            .iter()
            .find(|(file, _)| *file == filename)
            .unwrap()
            .1;
        let module = CssModule::parse(stylesheet, query.import.dialect);
        let definitions = module.definitions(&source[query.replace], Convention::default());
        let [location] = definitions.as_slice() else {
            panic!("{member}: expected one definition, got {definitions:?}")
        };
        assert_eq!(&stylesheet[location.range.clone()], token, "{member}");
        assert_eq!((location.line, location.column), point, "{member}");
    }
}
