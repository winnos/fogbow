use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    time::Duration,
};

use gpui::{TestAppContext, Window};
use tempest_process::ExitStatus;
use tempest_run::Target;
use tempest_text::{EditCommand, EditKind};

use crate::{
    foundation::Foundation,
    run_tests::{Fixture, wait},
    state::{
        actions::ActionId,
        dock::ToolWindowId,
        menu::Effect,
        problems_window::{ProblemNode, Tab},
        project_problems::{Source, Status},
        runs::{RunId, State},
    },
    tree::ContextMenuRequest,
};

const ERRORS: &str = "printf 'src/main.ts(2,3): error TS2322: bad value\nsrc/main.ts(3,2): error TS2304: missing name\n'; exit 2";
const ONE: &str = "printf 'src/main.ts(1,1): error TS1234: new error\n'; exit 1";
const HOLD: &str = "printf 'error TS1000: stopped output\n'; : > holding; exec /bin/sleep 30";

fn fake(f: &Fixture, body: &str) {
    let node = f.project.with_file_name("bin").join("node");
    fs::write(&node, "#!/bin/sh\nexec /bin/sh \"$@\"\n").unwrap();
    fs::set_permissions(node, fs::Permissions::from_mode(0o755)).unwrap();
    compiler(f, body);
}

fn compiler(f: &Fixture, body: &str) {
    let compiler = f.project.join("node_modules/typescript/bin/tsc");
    fs::create_dir_all(compiler.parent().unwrap()).unwrap();
    // Publish a new inode when replacing a script that is still executing.
    let replacement = compiler.with_extension("new");
    fs::write(&replacement, body).unwrap();
    fs::rename(replacement, compiler).unwrap();
}

fn project(f: &Fixture) {
    fs::create_dir(f.project.join("src")).unwrap();
    fs::write(f.project.join("src/main.ts"), "zero\nabcdef\nlast\n").unwrap();
    fs::write(f.project.join("tsconfig.json"), "{}").unwrap();
}

fn update<R>(
    f: &Fixture,
    cx: &mut TestAppContext,
    work: impl FnOnce(&mut Foundation, &mut Window, &mut gpui::Context<Foundation>) -> R,
) -> R {
    let view = f.view(cx);
    f.window
        .update(cx, |_, window, cx| {
            view.update(cx, |view, cx| work(view, window, cx))
        })
        .unwrap()
}

fn compile(f: &Fixture, config: Option<PathBuf>, cx: &mut TestAppContext) {
    update(f, cx, |view, window, cx| {
        view.compile_typescript(config, window, cx)
    });
}

fn revision(f: &Fixture, cx: &mut TestAppContext) -> u64 {
    f.view(cx)
        .read_with(cx, |view, _| view.code_quality.project.problems.revision)
}

fn wait_for_result(f: &Fixture, cx: &mut TestAppContext, previous: u64) {
    wait(cx, |cx| revision(f, cx) > previous);
}

fn codes(f: &Fixture, cx: &mut TestAppContext) -> Vec<String> {
    f.view(cx).read_with(cx, |view, _| {
        view.code_quality
            .project
            .problems
            .rows
            .values()
            .flatten()
            .map(|row| row.code.clone())
            .collect()
    })
}

fn first_result(f: &Fixture, cx: &mut TestAppContext) {
    let previous = revision(f, cx);
    compile(f, None, cx);
    wait_for_result(f, cx, previous);
}

fn run_id(f: &Fixture, cx: &mut TestAppContext) -> RunId {
    f.view(cx)
        .read_with(cx, |view, _| view.runs.model.current().unwrap().id)
}

fn status(f: &Fixture, cx: &mut TestAppContext) -> Option<String> {
    f.view(cx)
        .read_with(cx, |view, _| view.project_problems_header())
}

#[gpui::test]
fn compile_dispatches_the_project_command_with_the_project_root_as_cwd(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    project(&f);
    fake(&f, r#"printf '%s\n' "$PWD" "$@" > invoked"#);
    let previous = revision(&f, cx);
    update(&f, cx, |view, window, cx| {
        assert!(
            ActionId::CompileTypeScript
                .spec()
                .enabled(&view.action_context(), true)
        );
        window.dispatch_action(Box::new(crate::actions::CompileTypeScript), cx);
    });
    wait_for_result(&f, cx, previous);
    f.view(cx).read_with(cx, |view, _| {
        let run = view.runs.model.current().unwrap();
        let Target::Command { line, cwd } = &run.target else {
            panic!("expected a command");
        };
        assert_eq!(cwd, &f.project);
        assert_eq!(
            shlex::split(line).unwrap(),
            [
                "node",
                "node_modules/typescript/bin/tsc",
                "-p",
                "tsconfig.json",
                "--noEmit",
                "--pretty",
                "false"
            ]
        );
        assert!(view.dock.showing(ToolWindowId::Run));
    });
    let invocation = fs::read_to_string(f.project.join("invoked")).unwrap();
    assert_eq!(
        invocation.lines().collect::<Vec<_>>(),
        [
            f.project.to_str().unwrap(),
            "-p",
            "tsconfig.json",
            "--noEmit",
            "--pretty",
            "false"
        ]
    );
}

#[gpui::test]
fn completed_compile_shows_errors_and_project_problem_enter_navigates(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    project(&f);
    fake(&f, ERRORS);
    first_result(&f, cx);
    assert_eq!(codes(&f, cx), ["TS2322", "TS2304"]);
    assert_eq!(status(&f, cx).as_deref(), Some("Compile: tsconfig.json"));
    update(&f, cx, |view, window, cx| {
        assert_eq!(view.problems_window.model.tab, Tab::Project);
        view.show_tool_window(ToolWindowId::Problems, window, cx);
        view.sync_problems_window();
        let tree = view.problems_window.model.tree_mut();
        let group = tree.rows()[0].key.clone();
        if !tree.expanded().contains(&group) {
            tree.toggle(&group);
        }
        let row = tree.rows()[1].key.clone();
        tree.select(Some(row));
        window.refresh();
    });
    cx.run_until_parked();
    cx.simulate_keystrokes(f.window.into(), "enter");
    wait(cx, |cx| {
        f.view(cx).read_with(cx, |view, _| {
            view.documents.active().is_some_and(|doc| {
                doc.matches_file_path(&f.project.join("src/main.ts"))
                    && doc.selections.selections[0].head == "zero\nab".len()
            })
        })
    });
}

#[gpui::test]
fn compile_again_replaces_the_previous_rows(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    project(&f);
    fake(&f, ERRORS);
    first_result(&f, cx);
    assert_eq!(codes(&f, cx), ["TS2322", "TS2304"]);
    let id = run_id(&f, cx);
    fake(&f, ONE);
    first_result(&f, cx);
    assert_eq!(codes(&f, cx), ["TS1234"]);
    assert_eq!(run_id(&f, cx), id);
}

#[gpui::test]
fn a_successful_compile_with_no_errors_clears_the_rows(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    project(&f);
    fake(&f, ONE);
    first_result(&f, cx);
    assert_eq!(codes(&f, cx), ["TS1234"]);
    fake(&f, "exit 0");
    first_result(&f, cx);
    assert!(codes(&f, cx).is_empty());
    assert_eq!(status(&f, cx).as_deref(), Some("Compile: tsconfig.json"));
}

#[gpui::test]
fn a_nonzero_exit_without_diagnostics_reports_compile_failure(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    project(&f);
    fake(&f, "printf 'compiler crashed\n' >&2; exit 7");
    first_result(&f, cx);
    assert_eq!(
        status(&f, cx).as_deref(),
        Some("Compile: tsconfig.json · TypeScript compiler exited with code 7")
    );
    assert!(codes(&f, cx).is_empty());
}

#[gpui::test]
fn captured_stdout_is_bounded_and_parses_the_error_before_the_limit(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    project(&f);
    fake(
        &f,
        r#"
printf 'error TS9991: before limit\n'
/bin/dd if=/dev/zero bs=1048576 count=16 2>/dev/null
printf '\nerror TS9992: past limit\n'
exit 2
"#,
    );
    first_result(&f, cx);
    assert_eq!(codes(&f, cx), ["TS9991"]);
}

#[gpui::test]
fn a_config_with_spaces_and_shell_metacharacters_is_one_argument(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    project(&f);
    let config = "tsconfig.build ; $foo.json";
    fs::write(f.project.join(config), "{}").unwrap();
    fake(&f, r#"printf '%s\n' "$@" > invoked"#);
    let previous = revision(&f, cx);
    compile(&f, Some(config.into()), cx);
    wait_for_result(&f, cx, previous);
    let invocation = fs::read_to_string(f.project.join("invoked")).unwrap();
    assert_eq!(
        invocation.lines().collect::<Vec<_>>(),
        ["-p", config, "--noEmit", "--pretty", "false"]
    );
}

#[gpui::test]
fn compiling_while_the_automatic_check_is_off_still_sets_the_compile_header(
    cx: &mut TestAppContext,
) {
    let f = Fixture::new(cx, true);
    project(&f);
    fake(&f, ONE);
    update(&f, cx, |view, _, cx| {
        view.settings.project_errors = false;
        view.sync_project_errors(cx);
    });
    first_result(&f, cx);
    assert_eq!(codes(&f, cx), ["TS1234"]);
    assert_eq!(status(&f, cx).as_deref(), Some("Compile: tsconfig.json"));
    f.view(cx).read_with(cx, |view, _| {
        assert_eq!(view.code_quality.project.problems.status, Status::Done);
    });
}

#[gpui::test]
fn missing_typescript_sets_a_visible_status_without_a_run(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    project(&f);
    compile(&f, None, cx);
    wait(cx, |cx| {
        status(&f, cx).as_deref() == Some("TypeScript was not found in this project")
    });
    f.view(cx).read_with(cx, |view, _| {
        assert!(view.runs.model.entries().is_empty());
        assert!(view.dock.showing(ToolWindowId::Problems));
    });
}

#[gpui::test]
fn the_tree_row_compiles_the_selected_configuration_directly(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    project(&f);
    fake(&f, ONE);
    let config = "tsconfig.build.json";
    fs::write(f.project.join(config), "{}").unwrap();
    let previous = revision(&f, cx);
    update(&f, cx, |view, _, cx| {
        view.open_tree_menu(
            ContextMenuRequest {
                key: crate::state::tree::NodeKey::new(),
                path: f.project.join(config),
                folder: false,
                expanded: false,
                pointer: Default::default(),
                label: Default::default(),
            },
            cx,
        );
        let menu = view.menu.as_ref().unwrap();
        let row = menu.state.levels[0]
            .rows
            .iter()
            .find(|row| row.action == Some(ActionId::CompileTypeScript))
            .unwrap();
        assert!(row.enabled);
    });
    cx.run_until_parked();
    update(&f, cx, |view, window, cx| {
        view.menu_effect(Effect::Run(ActionId::CompileTypeScript), window, cx)
    });
    wait_for_result(&f, cx, previous);
    assert_eq!(
        status(&f, cx).as_deref(),
        Some("Compile: tsconfig.build.json")
    );
}

#[gpui::test]
fn stop_keeps_existing_rows_even_if_stdout_had_diagnostics(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    project(&f);
    fake(&f, ONE);
    first_result(&f, cx);
    let previous = revision(&f, cx);
    fake(&f, HOLD);
    compile(&f, None, cx);
    wait(cx, |_| f.project.join("holding").is_file());
    assert_eq!(codes(&f, cx), ["TS1234"]);
    let id = run_id(&f, cx);
    update(&f, cx, |view, _, cx| view.stop_run(id, cx));
    wait(cx, |cx| {
        matches!(f.state(id, cx), State::Exited(_) | State::Stopped)
    });
    assert_eq!(revision(&f, cx), previous);
    assert_eq!(codes(&f, cx), ["TS1234"]);
}

#[gpui::test]
fn rerun_while_compiling_only_publishes_the_replacement_stdout_once(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    project(&f);
    fake(&f, HOLD);
    let previous = revision(&f, cx);
    compile(&f, None, cx);
    wait(cx, |_| f.project.join("holding").is_file());
    let id = run_id(&f, cx);
    fake(&f, ONE);
    update(&f, cx, |view, _, cx| view.rerun(id, cx));
    wait_for_result(&f, cx, previous);
    assert_eq!(codes(&f, cx), ["TS1234"]);
    assert_eq!(revision(&f, cx), previous + 1);
    assert_eq!(f.state(id, cx), State::Exited(ExitStatus::Code(1)));
}

#[gpui::test]
fn compile_is_disabled_in_an_untrusted_project(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, false);
    project(&f);
    fake(&f, ": > invoked");
    compile(&f, None, cx);
    cx.run_until_parked();
    f.view(cx).read_with(cx, |view, _| {
        assert!(
            !ActionId::CompileTypeScript
                .spec()
                .enabled(&view.action_context(), true)
        );
        assert!(view.runs.model.entries().is_empty());
    });
    assert!(!f.project.join("invoked").exists());
}

#[gpui::test]
fn compile_keeps_config_and_problem_labels_relative_through_a_symlink(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    project(&f);
    fake(&f, ERRORS);
    let alias = f.project.with_file_name("linked");
    symlink(&f.project, &alias).unwrap();
    let previous = revision(&f, cx);
    update(&f, cx, |view, window, cx| {
        view.project_root = Some(alias.clone());
        view.compile_typescript(Some(alias.join("tsconfig.json")), window, cx);
    });
    wait_for_result(&f, cx, previous);
    assert_eq!(status(&f, cx).as_deref(), Some("Compile: tsconfig.json"));
    update(&f, cx, |view, window, cx| {
        view.show_tool_window(ToolWindowId::Problems, window, cx);
        view.sync_problems_window();
        let tree = view.problems_window.model.tree();
        let row = tree.rows().first().unwrap();
        assert!(
            matches!(tree.get(&row.key), Some(ProblemNode::File { label, .. }) if label == "src/main.ts")
        );
    });
}

#[gpui::test]
fn compile_cancels_the_running_check_and_the_next_save_checks_the_chosen_config(
    cx: &mut TestAppContext,
) {
    let f = Fixture::new(cx, true);
    project(&f);
    fake(&f, HOLD);
    let config = "tsconfig.build.json";
    fs::write(f.project.join(config), "{}").unwrap();
    fs::write(
        f.project.with_file_name("bin").join("node"),
        r#"#!/bin/sh
if [ "$1" != -e ]; then exec /bin/sh "$@"; fi
printf '%s\n' "$5" >> checks
if [ "$5" = tsconfig.json ]; then
    printf '%s\n' "$$" > old-check
    exec /bin/sleep 30
fi
printf 'error TS5555: automatic check\n'
exit 2
"#,
    )
    .unwrap();
    update(&f, cx, |view, _, cx| {
        view.lsp_environment.path = f.project.with_file_name("bin").into_os_string();
        view.settings.project_errors = false;
        view.sync_project_errors(cx);
        view.settings.project_errors = true;
        view.sync_project_errors(cx);
        view.open_document(f.project.join("src/main.ts"), cx);
    });
    wait(cx, |cx| {
        f.project.join("old-check").is_file()
            && f.view(cx).read_with(cx, |view, _| view.documents_ready())
    });
    let pid: i32 = fs::read_to_string(f.project.join("old-check"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    update(&f, cx, |view, _, _| {
        view.code_quality
            .project
            .problems
            .replace(tempest_format::parse_tsc_output(
                &f.project,
                "error TS7560: previously reported",
            ));
    });
    let previous = revision(&f, cx);
    compile(&f, Some(config.into()), cx);
    wait(cx, |_| {
        f.project.join("holding").is_file() && unsafe { libc::kill(pid, 0) } != 0
    });
    cx.executor().advance_clock(Duration::from_secs(2));
    update(&f, cx, |view, _, cx| view.sync_project_errors(cx));
    assert_eq!(
        fs::read_to_string(f.project.join("checks")).unwrap(),
        "tsconfig.json\n"
    );
    assert_eq!(revision(&f, cx), previous);
    assert_eq!(codes(&f, cx), ["TS7560"]);

    compiler(&f, ONE);
    let id = run_id(&f, cx);
    update(&f, cx, |view, _, cx| view.rerun(id, cx));
    wait_for_result(&f, cx, previous);
    update(&f, cx, |view, _, cx| view.sync_project_errors(cx));
    assert_eq!(
        fs::read_to_string(f.project.join("checks")).unwrap(),
        "tsconfig.json\n"
    );
    assert_eq!(codes(&f, cx), ["TS1234"]);

    update(&f, cx, |view, _, cx| {
        view.edit(EditCommand::Insert("saved "), EditKind::Isolated, cx);
        view.save_document(view.documents.active.unwrap(), cx);
    });
    wait(cx, |cx| {
        f.view(cx)
            .read_with(cx, |view, _| view.documents.successful_save_revision() > 0)
    });
    update(&f, cx, |view, _, cx| view.sync_project_errors(cx));
    cx.executor().advance_clock(Duration::from_secs(2));
    wait(cx, |cx| codes(&f, cx) == ["TS5555"]);
    assert_eq!(
        fs::read_to_string(f.project.join("checks")).unwrap(),
        "tsconfig.json\ntsconfig.build.json\n"
    );
    f.view(cx).read_with(cx, |view, _| {
        assert_eq!(view.code_quality.project.problems.source, Source::Check);
    });
}

#[gpui::test]
fn switching_projects_resets_the_compiler_configuration_and_results(cx: &mut TestAppContext) {
    let f = Fixture::new(cx, true);
    project(&f);
    fake(&f, ONE);
    first_result(&f, cx);
    f.view(cx).read_with(cx, |view, _| {
        assert_eq!(
            view.code_quality.project.tsconfig.as_deref(),
            Some(Path::new("tsconfig.json"))
        )
    });
    cx.update(|app| {
        app.dispatch_action(&crate::project_switch::OpenRecentProject {
            path: f.next.clone(),
        })
    });
    wait(cx, |cx| {
        f.view(cx)
            .read_with(cx, |view, _| view.project_root.as_ref() == Some(&f.next))
    });
    f.view(cx).read_with(cx, |view, _| {
        assert!(view.code_quality.project.tsconfig.is_none());
        assert!(view.code_quality.project.problems.rows.is_empty());
        assert_eq!(view.code_quality.project.problems.source, Source::Check);
    });
}
