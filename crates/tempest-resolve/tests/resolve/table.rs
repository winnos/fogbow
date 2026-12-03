use super::Project;
use tempest_resolve::{AliasTable, Via, load_table};

fn table(project: &Project) -> AliasTable {
    load_table(
        &project.root,
        project.importer.parent().unwrap(),
        &project.trust,
    )
    .unwrap()
}

#[test]
fn table_lists_tsconfig_then_bundler_entries() {
    let project = Project::trusted();
    project.file(
        "tsconfig.json",
        r##"{"compilerOptions":{"paths":{"#lib/*":["src/lib/*"]}}}"##,
    );
    project.file(
        "vite.config.ts",
        "export default { resolve: { alias: { '@': './src' } } };",
    );
    project.file(
        "webpack.config.js",
        "module.exports = { resolve: { alias: { 'Utils$': './src/main.ts' } } };",
    );
    let table = table(&project);
    assert_eq!(
        table
            .rules
            .iter()
            .map(|rule| (rule.key.as_str(), rule.exact))
            .collect::<Vec<_>>(),
        [("#lib/*", false), ("@", false), ("Utils", true)]
    );
    assert!(matches!(table.rules[0].via, Via::TsconfigPaths { .. }));
    assert_eq!(table.resolve("Utils").unwrap().path, project.importer);
    assert!(table.resolve("Utils/file").is_none());
}

#[test]
fn table_reports_unsupported_entries() {
    let project = Project::trusted();
    let path = project.file("vite.config.ts", "export default {resolve:{alias:[{find:/^x/,replacement:'./src'},{find:'dynamic',replacement:()=>root}]}};");
    let table = table(&project);
    assert!(table.rules.is_empty());
    assert_eq!(table.unsupported.len(), 2);
    assert_eq!(table.unsupported[0].config, path);
    assert_eq!(table.unsupported[1].key.as_deref(), Some("dynamic"));
}

#[test]
fn table_inputs_carry_mtime_and_length() {
    let project = Project::trusted();
    let base = project.file(
        "tsconfig.base.json",
        r#"{"compilerOptions":{"baseUrl":"src"}}"#,
    );
    project.file("tsconfig.json", r#"{"extends":"./tsconfig.base.json"}"#);
    let table = table(&project);
    let input = table
        .inputs
        .iter()
        .find(|input| input.path == base)
        .unwrap();
    assert_eq!(input.modified, base.metadata().unwrap().modified().unwrap());
    assert_eq!(input.length, base.metadata().unwrap().len());
    assert!(table.is_current());
    project.file("tsconfig.base.json", "{}");
    assert!(!table.is_current());
}

#[test]
fn table_is_refused_when_untrusted() {
    let project = Project::untrusted();
    project.file("tsconfig.json", "invalid");
    assert!(matches!(
        load_table(&project.root, &project.root, &project.trust),
        Err(tempest_resolve::ResolveError::Untrusted)
    ));
}
