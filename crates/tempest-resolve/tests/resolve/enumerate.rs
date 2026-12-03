use super::Project;
use tempest_resolve::{enumerate, load_table};

fn sample() -> Project {
    let project = Project::trusted();
    project.file(
        "vite.config.ts",
        "export default { resolve: {alias: {'@': './src', '~assets':'./src/assets'}} };",
    );
    project.file(
        "tsconfig.json",
        r##"{"compilerOptions":{"paths":{"#lib/*":["src/lib/*"]}}}"##,
    );
    project.file("src/components/Button.ts", "");
    project.file("src/components/Panel.vue", "");
    project.file("src/assets/logo.ts", "");
    project.file("src/lib/format.ts", "");
    project
}

fn complete(project: &Project, prefix: &str) -> Vec<String> {
    let dir = project.importer.parent().unwrap();
    let table = load_table(&project.root, dir, &project.trust).unwrap();
    enumerate(&table, dir, prefix)
}

#[test]
fn enumerate_offers_alias_keys_for_a_prefix() {
    let project = sample();
    assert_eq!(complete(&project, "~"), ["~assets/"]);
    assert_eq!(complete(&project, "#l"), ["#lib/"]);
}

#[test]
fn enumerate_lists_the_target_directory_after_a_key() {
    let project = sample();
    assert_eq!(complete(&project, "@/comp"), ["@/components/"]);
    assert_eq!(complete(&project, "#lib/f"), ["#lib/format"]);
}

#[test]
fn enumerate_drops_script_extensions_and_keeps_vue() {
    let project = sample();
    assert_eq!(
        complete(&project, "@/components/"),
        ["@/components/Button", "@/components/Panel.vue"]
    );
}

#[test]
fn enumerate_stops_at_the_cap() {
    let project = sample();
    for index in 0..2_001 {
        project.file(&format!("src/components/Test{index:04}.ts"), "");
    }
    let rows = complete(&project, "@/components/Test");
    assert_eq!(rows.len(), 2_000);
    assert!(rows.windows(2).all(|pair| pair[0] < pair[1]));
}
