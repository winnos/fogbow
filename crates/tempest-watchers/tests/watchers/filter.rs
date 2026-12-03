use super::*;

fn problems(template: &str, script: &str) -> (Project, Vec<Problem>) {
    let project = Project::new();
    project.rule(&filter(template));
    project.tool(script);
    project.file("check.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["check.ts"]);
    assert_eq!(started(&watchers), None);
    let (status, problems) = finished(&watchers);
    assert_eq!(status, Some(ExitStatus::Code(0)));
    (project, problems)
}

#[test]
fn default_template_extracts_path_line_column_and_message() {
    let (_, problems) = problems(FILTER, "printf '/tmp/a.ts:12:4: missing: name\\r\\n'");
    assert_eq!(
        problems,
        [Problem {
            path: PathBuf::from("/tmp/a.ts"),
            line: 12,
            column: Some(4),
            message: "missing: name".into(),
        }]
    );
}

#[test]
fn template_without_column_leaves_it_none() {
    let (project, problems) =
        problems("$FILE_PATH$:$LINE$: $MESSAGE$", "printf 'a.ts:1: error\\n'");
    assert_eq!(
        problems,
        [Problem {
            path: project.root.join("a.ts"),
            line: 1,
            column: None,
            message: "error".into(),
        }]
    );
}

#[test]
fn literal_regex_characters_in_the_template_are_escaped() {
    let (_, problems) = problems(
        "[$FILE_PATH$] ($LINE$+$COLUMN$) .* $MESSAGE$",
        "printf '[a.ts] (2+5) .* error\\na.ts 2+5 xyz not a problem\\n'",
    );
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].message, "error");
}

#[test]
fn non_matching_lines_are_ignored() {
    let (_, problems) = problems(
        "[$FILE_PATH$]:$LINE$: $MESSAGE$!",
        "printf 'prefix [a.ts]:2: missing!\\n[a.ts]:2: missing! suffix\\n[a.ts]:NaN: missing!\\n[a.ts]:4294967296: overflow!\\n'",
    );
    assert!(problems.is_empty());
}

#[test]
fn line_split_across_two_chunks_is_parsed_once() {
    let project = Project::new();
    project.rule(&filter(FILTER));
    project.tool("printf 'check.ts:2:'\nwhile [ ! -f release ]; do /bin/sleep 0.01; done\nprintf '3: split\\n'");
    project.file("check.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["check.ts"]);
    assert_eq!(started(&watchers), None);
    assert!(
        matches!(receive(&watchers), WatcherEvent::Output { stream: Stream::Stdout, bytes, .. } if bytes == b"check.ts:2:")
    );
    project.file("release", "");
    assert_eq!(
        finished(&watchers),
        (
            Some(ExitStatus::Code(0)),
            vec![Problem {
                path: project.root.join("check.ts"),
                line: 2,
                column: Some(3),
                message: "split".into(),
            }]
        )
    );
}

#[test]
fn final_line_without_a_newline_is_flushed() {
    let (_, mut problems) = problems(
        FILTER,
        "printf 'a.ts:2:3: stdout'\nprintf 'b.ts:3:4: stderr' >&2",
    );
    problems.sort_by_key(|problem| problem.line);
    assert_eq!(
        problems
            .iter()
            .map(|problem| problem.message.as_str())
            .collect::<Vec<_>>(),
        ["stdout", "stderr"]
    );
}

#[test]
fn relative_path_resolves_against_the_cwd() {
    let project = Project::new();
    project.rule(&format!(r#""cwd":"src",{}"#, filter(FILTER)));
    project.tool("printf 'check.ts:1:2: error\\n'");
    let file = project.file("src/check.ts", "");
    let (watchers, tx) = project.watch();
    changes(&tx, &["src/check.ts"]);
    assert_eq!(started(&watchers), None);
    assert_eq!(
        finished(&watchers),
        (
            Some(ExitStatus::Code(0)),
            vec![Problem {
                path: file,
                line: 1,
                column: Some(2),
                message: "error".into(),
            }]
        )
    );
}

#[test]
fn a_run_bounds_the_number_of_retained_problems() {
    let (_, problems) = problems(
        FILTER,
        "i=0; while [ \"$i\" -lt 1024 ]; do printf 'check.ts:1:2: error\\n'; i=$((i+1)); done",
    );
    assert_eq!(problems.len(), 512);
}
