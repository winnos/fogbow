use super::Project;
use tempest_resolve::{load_table, paths_overlay, reverse_terms};

#[test]
fn reverse_terms_cover_prefix_exact_and_index_spellings() {
    let project = Project::trusted();
    let target = project.file("src/widget/index.ts", "");
    project.file(
        "vite.config.ts",
        "export default {resolve:{alias:{'@':'./src'}}};",
    );
    project.file(
        "webpack.config.js",
        "module.exports={resolve:{alias:{'Widget$':'./src/widget'}}};",
    );
    let table = load_table(&project.root, &project.root, &project.trust).unwrap();
    let (terms, catch_all) = reverse_terms(&table, &target);
    for term in ["@/widget", "@/widget/index", "@/widget/index.ts", "Widget"] {
        assert!(terms.contains(term), "{term}: {terms:?}");
        assert_eq!(table.resolve(term).unwrap().path, target);
    }
    assert!(!catch_all);
}

#[test]
fn reverse_terms_include_tsconfig_and_bundler_rules() {
    let project = Project::trusted();
    let target = project.file("src/format.ts", "");
    project.file(
        "tsconfig.json",
        r##"{"compilerOptions":{"paths":{"#lib/*":["src/*"]}}}"##,
    );
    project.file(
        "vite.config.ts",
        "export default {resolve:{alias:{'@':'./src'}}};",
    );
    let table = load_table(&project.root, &project.root, &project.trust).unwrap();
    let (terms, _) = reverse_terms(&table, &target);
    assert!(terms.contains("#lib/format"));
    assert!(terms.contains("@/format"));
}

#[test]
fn a_catch_all_alias_reports_no_literal() {
    let project = Project::trusted();
    let target = project.file("src/format.ts", "");
    project.file(
        "tsconfig.json",
        r#"{"compilerOptions":{"paths":{"*":["src/format.ts"]}}}"#,
    );
    let table = load_table(&project.root, &project.root, &project.trust).unwrap();
    let (terms, catch_all) = reverse_terms(&table, &target);
    assert!(terms.is_empty());
    assert!(catch_all);
}

#[test]
fn paths_overlay_maps_prefix_and_exact_keys() {
    let project = Project::trusted();
    let target = project.file("src/format.ts", "");
    project.file(
        "vite.config.ts",
        "export default {resolve:{alias:{'@':'./src'}}};",
    );
    project.file(
        "webpack.config.js",
        "module.exports={resolve:{alias:{'Format$':'./src/format.ts'}}};",
    );
    let table = load_table(&project.root, &project.root, &project.trust).unwrap();
    let overlay = paths_overlay(&table);
    assert_eq!(overlay.paths["@"], [project.root.join("src")]);
    assert_eq!(overlay.paths["@/*"], [project.root.join("src/*")]);
    assert_eq!(overlay.paths["Format"], [target]);
    assert!(!overlay.paths.contains_key("Format/*"));
    assert!(overlay.unsupported.is_empty());
}

#[test]
fn a_package_alias_is_not_in_the_overlay() {
    let project = Project::trusted();
    project.file(
        "webpack.config.js",
        "module.exports={resolve:{alias:{react:'preact/compat'}}};",
    );
    let table = load_table(&project.root, &project.root, &project.trust).unwrap();
    let overlay = paths_overlay(&table);
    assert!(overlay.paths.is_empty());
    assert_eq!(
        overlay.unsupported.into_iter().collect::<Vec<_>>(),
        ["react"]
    );
}
