use super::*;
use tempest_watchers::Failure;

#[test]
fn expand_output_paths_applies_the_file_macros() {
    let project = Project::new();
    project
        .rule(r#""output_paths":["dist/$FileName$", "$FileDir$/$FileNameWithoutExtension$.css"],"#);
    let rules = tempest_watchers::load_rules(&project.root, &project.trust).unwrap();
    let file = project.file("src/check.ts", "");
    assert_eq!(
        tempest_watchers::expand_output_paths(&rules[0], &project.root, Some(&file)).unwrap(),
        [
            project.root.join("dist/check.ts"),
            project.root.join("src/check.css")
        ]
    );
}

#[test]
fn file_macros_expand_for_the_changed_file() {
    let project = Project::new();
    project.rule(r#""args":["$FilePath$","$FileDir$","$FileName$","$FileNameWithoutExtension$"],"#);
    project.tool(r#"printf '%s\n' "$@""#);
    let file = project.file("src/a.test.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["src/a.test.ts"]);
    assert_eq!(started(&watchers), Some(file.clone()));
    assert_eq!(
        stdout(&watchers),
        format!(
            "{}\n{}\na.test.ts\na.test\n",
            file.display(),
            project.root.join("src").display()
        )
    );
}

#[test]
fn project_root_macro_expands_in_cwd() {
    let project = Project::new();
    project.rule(r#""cwd":"$ProjectRoot$/src", "#);
    project.tool("pwd -P");
    project.file("src/check.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["src/check.ts"]);
    assert_eq!(started(&watchers), None);
    assert_eq!(
        stdout(&watchers).trim_end(),
        project.root.join("src").to_str().unwrap()
    );
}

#[test]
fn argument_with_spaces_stays_one_argument() {
    let project = Project::new();
    project.rule(r#""args":["--input=$FilePath$", "literal ; $(exit 1)"], "#);
    project.tool(r#"printf '%s\n' "$#" "$1" "$2""#);
    let file = project.file("two words.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["two words.ts"]);
    assert_eq!(started(&watchers), Some(file.clone()));
    assert_eq!(
        stdout(&watchers),
        format!("2\n--input={}\nliteral ; $(exit 1)\n", file.display())
    );
}

#[test]
fn unknown_macro_is_unresolved() {
    let project = Project::new();
    project.rule(r#""args":["prefix-$Other$-suffix"],"#);
    project.tool("exit 0");
    project.file("check.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["check.ts"]);
    assert!(matches!(receive(&watchers), WatcherEvent::Disabled {
        rule, failure: Failure::UnresolvedMacro(token)
    } if rule == "check" && token == "$Other$"));
}
