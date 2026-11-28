use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use gpui::{TestAppContext, VisualTestContext};
use gpui_component::Root;
use serde_json::json;
use tempest_text::{EditCommand, EditKind};

use crate::{
    actions, project_switch,
    refactor_test_support::Workbench,
    reformat_tests::{
        formatting_methods, open, ready, requests, response, select, wait_for_rejected_edit,
        wait_for_text, with_fake_formatters, with_pinned_server,
    },
    state::{
        lsp::tests::{Fixture, assert_process_groups_stopped, process_group_alive},
        theme::Appearance,
    },
    theme_adapter::{self, ThemeAdapter},
};

const DECLARED: &str = r#"{"devDependencies":{"prettier":"3.9.10"}}"#;
const SOURCE: &str = "let a=1;\nlet keep = 2;\nlet b=3;\n";
const FORMATTED: &str = "let a = 1;\nlet keep = 2;\nlet b = 3;\n";
const FORMAT: &str = "printf '%s\\n' \"$PWD\" > prettier-ran\n/bin/cat >/dev/null\nprintf 'let a = 1;\\nlet keep = 2;\\nlet b = 3;\\n'";
const HOLD: &str = "/bin/sleep 60 &\nprintf '%s %s\\n' \"$$\" \"$!\" > pids\nwait";

fn local_tool(root: &Path, name: &str, script: &str) {
    let path = root.join("node_modules/.bin").join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn with_prettier(cx: &mut TestAppContext, suite: impl FnOnce(&mut Workbench, &Fixture)) {
    with_fake_formatters(cx, true, true, suite);
}

fn assert_prettier(work: &mut Workbench, fixture: &Fixture, file: &str, cwd: &Path) {
    let id = open(work, file, SOURCE);
    ready(work);
    work.keys("alt-cmd-l");
    wait_for_text(work, id, FORMATTED);
    assert_eq!(
        fs::read_to_string(cwd.join("prettier-ran"))
            .unwrap()
            .trim_end(),
        cwd.canonicalize().unwrap().to_str().unwrap()
    );
    assert!(requests(fixture).is_empty());
}

fn assert_tsserver(work: &mut Workbench, fixture: &Fixture) {
    let id = open(work, "a.ts", SOURCE);
    ready(work);
    response(
        fixture,
        vec![json!({
            "range": {"start": {"line": 0, "character": 5}, "end": {"line": 0, "character": 6}},
            "newText": " = "
        })],
    );
    work.keys("alt-cmd-l");
    wait_for_text(work, id, "let a = 1;\nlet keep = 2;\nlet b=3;\n");
    let sent = requests(fixture);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["method"], "textDocument/formatting");
    assert!(!fixture.root.join("prettier-ran").exists());
}

#[gpui::test]
fn declared_in_dev_dependencies_routes_to_prettier_and_sends_no_formatting_request(
    cx: &mut TestAppContext,
) {
    with_prettier(cx, |work, fixture| {
        work.write("package.json", DECLARED);
        work.write(".prettierrc", "{}");
        local_tool(&fixture.root, "prettier", FORMAT);
        assert_prettier(work, fixture, "a.ts", &fixture.root);
    });
}

#[gpui::test]
fn declared_in_dependencies_routes_to_prettier(cx: &mut TestAppContext) {
    with_prettier(cx, |work, fixture| {
        work.write("package.json", r#"{"dependencies":{"prettier":"3.9.10"}}"#);
        local_tool(&fixture.root, "prettier", FORMAT);
        assert_prettier(work, fixture, "a.ts", &fixture.root);
    });
}

#[gpui::test]
fn declared_without_any_config_file_routes_to_prettier(cx: &mut TestAppContext) {
    with_prettier(cx, |work, fixture| {
        work.write("package.json", DECLARED);
        local_tool(&fixture.root, "prettier", FORMAT);
        assert_prettier(work, fixture, "a.ts", &fixture.root);
    });
}

#[gpui::test]
fn a_prettierrc_without_a_declaration_routes_to_tsserver(cx: &mut TestAppContext) {
    with_prettier(cx, |work, fixture| {
        work.write("package.json", "{}");
        work.write(".prettierrc", "{}");
        local_tool(&fixture.root, "prettier", FORMAT);
        assert_tsserver(work, fixture);
    });
}

#[gpui::test]
fn nothing_declared_routes_to_tsserver(cx: &mut TestAppContext) {
    with_prettier(cx, assert_tsserver);
}

#[gpui::test]
fn a_root_declaration_covers_a_package_without_one_and_runs_in_that_package(
    cx: &mut TestAppContext,
) {
    with_prettier(cx, |work, fixture| {
        work.write("package.json", DECLARED);
        let package = fixture.root.join("packages/app");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("package.json"), "{}").unwrap();
        local_tool(&fixture.root, "prettier", FORMAT);
        assert_prettier(work, fixture, "packages/app/a.ts", &package);
    });
}

#[gpui::test]
fn a_declaration_above_the_project_root_is_ignored(cx: &mut TestAppContext) {
    with_prettier(cx, |work, fixture| {
        fs::write(fixture.temp.path().join("package.json"), DECLARED).unwrap();
        local_tool(&fixture.root, "prettier", FORMAT);
        assert_tsserver(work, fixture);
    });
}

#[gpui::test]
fn prettier_enabled_false_routes_to_tsserver(cx: &mut TestAppContext) {
    with_fake_formatters(cx, true, false, |work, fixture| {
        work.write("package.json", DECLARED);
        local_tool(&fixture.root, "prettier", FORMAT);
        assert_tsserver(work, fixture);
    });
}

fn assert_error(work: &mut Workbench, reason: &str) {
    let id = open(work, "a.ts", SOURCE);
    ready(work);
    work.keys("alt-cmd-l");
    work.until("Prettier did not show its error", |work| {
        work.read(|view, _| view.code_quality.notice.is_some())
    });
    assert_eq!(
        work.read(|view, _| view.code_quality.notice.as_ref().unwrap().0.clone()),
        reason
    );
    assert_eq!(work.text(id), SOURCE);
}

#[gpui::test]
fn a_missing_bin_leaves_the_buffer_unchanged_names_the_tool_and_asks_tsserver_nothing(
    cx: &mut TestAppContext,
) {
    with_prettier(cx, |work, fixture| {
        work.write("package.json", DECLARED);
        assert_error(work, "Project-local prettier was not found");
        assert!(requests(fixture).is_empty());
    });
}

#[gpui::test]
fn an_untrusted_folder_never_runs_prettier_and_names_trust(cx: &mut TestAppContext) {
    with_pinned_server(cx, true, |work, trace| {
        local_tool(&work.root, "prettier", FORMAT);
        assert_error(
            work,
            "Folder is not trusted. Reopen it and choose Trust to run Prettier.",
        );
        assert!(!work.root.join("prettier-ran").exists());
        assert!(formatting_methods(trace).is_empty());
    });
}

#[gpui::test]
fn a_prettier_failure_leaves_the_buffer_unchanged_and_shows_its_reason(cx: &mut TestAppContext) {
    with_prettier(cx, |work, fixture| {
        work.write("package.json", DECLARED);
        local_tool(
            &fixture.root,
            "prettier",
            ": > prettier-ran\nprintf '%s\\n' \"$2: SyntaxError: invalid expression\" 'second line' >&2\nexit 2",
        );
        assert_error(
            work,
            "Tool exited with code 2: a.ts: SyntaxError: invalid expression second line",
        );
        assert!(fixture.root.join("prettier-ran").is_file());
        assert!(requests(fixture).is_empty());
    });
}

#[gpui::test]
fn a_non_string_version_or_malformed_manifest_routes_to_tsserver(cx: &mut TestAppContext) {
    with_prettier(cx, |work, fixture| {
        work.write("package.json", r#"{"dependencies":{"prettier":true}}"#);
        local_tool(&fixture.root, "prettier", FORMAT);
        assert_tsserver(work, fixture);
    });
    with_prettier(cx, |work, fixture| {
        work.write("package.json", r#"{"devDependencies":{"prettier":"3.9.10""#);
        local_tool(&fixture.root, "prettier", FORMAT);
        assert_tsserver(work, fixture);
    });
}

#[gpui::test]
fn declaring_prettier_while_the_project_is_open_routes_on_the_next_press(cx: &mut TestAppContext) {
    with_prettier(cx, |work, fixture| {
        work.write("package.json", "{}");
        local_tool(&fixture.root, "prettier", FORMAT);
        assert_tsserver(work, fixture);
        work.write("package.json", DECLARED);
        let id = work.read(|view, _| view.documents.active.unwrap());
        work.keys("alt-cmd-l");
        wait_for_text(work, id, FORMATTED);
        assert!(fixture.root.join("prettier-ran").is_file());
        assert_eq!(requests(fixture).len(), 1);
    });
}

fn pinned_prettier(work: &Workbench, fixture: &Fixture) -> PathBuf {
    let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ts-sample");
    let prettier = sample
        .join("node_modules/.bin/prettier")
        .canonicalize()
        .expect("Run fixtures/ts-sample/prepare.sh first");
    fs::copy(
        sample.join("package.json"),
        fixture.root.join("package.json"),
    )
    .unwrap();
    symlink(&prettier, fixture.root.join("pinned-prettier")).unwrap();
    let node = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|directory| directory.join("node"))
        .find(|candidate| candidate.is_file())
        .expect("Run Prettier fixture tests with Node on PATH");
    let stub_node = work.root.join("node_modules/.bin/node");
    fs::remove_file(&stub_node).unwrap();
    symlink(node.canonicalize().unwrap(), stub_node).unwrap();
    local_tool(
        &fixture.root,
        "prettier",
        "printf '%s\\n' \"$$\" > prettier-ran\nexec ./pinned-prettier \"$@\"",
    );
    prettier
}

#[gpui::test]
fn zero_config_reformat_equals_the_prettier_cli_output(cx: &mut TestAppContext) {
    with_prettier(cx, |work, fixture| {
        let prettier = pinned_prettier(work, fixture);
        let id = open(work, "a.ts", SOURCE);
        ready(work);
        let output = Command::new(prettier)
            .current_dir(&fixture.root)
            .args(["--stdin-filepath", "a.ts"])
            .stdin(Stdio::from(
                fs::File::open(fixture.root.join("a.ts")).unwrap(),
            ))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let expected = String::from_utf8(output.stdout).unwrap();
        assert_ne!(expected, SOURCE);
        work.update(|view, _, _| view.documents.get_mut(id).unwrap().breakpoints.toggle(1));
        work.keys("alt-cmd-l");
        wait_for_text(work, id, &expected);
        assert!(fixture.root.join("prettier-ran").is_file());
        assert!(requests(fixture).is_empty());
        assert_eq!(
            work.read(|view, _| view.documents.get(id).unwrap().breakpoints.enabled_lines()),
            [2]
        );
        work.keys("cmd-z");
        assert_eq!(work.text(id), SOURCE);
        assert!(work.read(|view, _| !view.documents.get(id).unwrap().history.can_undo()));
    });
}

#[gpui::test]
fn an_ignored_file_is_unchanged_without_an_error(cx: &mut TestAppContext) {
    with_prettier(cx, |work, fixture| {
        pinned_prettier(work, fixture);
        work.write(".prettierignore", "ignored.js\n");
        let id = open(work, "ignored.js", SOURCE);
        ready(work);
        let (done, completed) = std::sync::mpsc::channel();
        work.update(|view, _, cx| {
            let (task, _) = view.format_edit(id, None, cx);
            cx.spawn(async move |view, cx| {
                let result = task.await.and_then(|edit| {
                    view.update(cx, |view, cx| view.apply_quality_edit(id, edit, cx))
                        .expect("editor stayed open")
                });
                done.send(result).unwrap();
            })
            .detach();
        });
        work.until("the ignored file did not complete", |_| {
            match completed.try_recv() {
                Ok(result) => {
                    assert!(!result.unwrap(), "ignored file generated an edit");
                    true
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => false,
                Err(error) => panic!("{error}"),
            }
        });
        assert_eq!(work.text(id), SOURCE);
        assert!(fixture.root.join("prettier-ran").is_file());
        assert!(requests(fixture).is_empty());
        assert!(work.read(|view, _| view.code_quality.notice.is_none()));
    });
}

#[gpui::test]
fn selection_reformat_passes_range_offsets_in_prettiers_unit(cx: &mut TestAppContext) {
    with_prettier(cx, |work, fixture| {
        pinned_prettier(work, fixture);
        local_tool(
            &fixture.root,
            "prettier",
            "printf '%s\\n' \"$@\" > args\nexec ./pinned-prettier \"$@\"",
        );
        let prefix = "const pre={value:\"tiếng Việt 🦀\"};";
        let source = format!("{prefix}\r\nlet a=1;\r\nlet b=3;\r\n");
        let id = open(work, "a.ts", &source);
        ready(work);
        let start = prefix.len() + 1;
        select(work, start, start + "let a=1;".len());
        work.keys("alt-cmd-l");
        wait_for_text(work, id, &format!("{prefix}\r\nlet a = 1;\r\nlet b=3;\r\n"));
        let args = fs::read_to_string(fixture.root.join("args")).unwrap();
        let path = work.root.join("a.ts");
        assert_eq!(
            args.lines().collect::<Vec<_>>(),
            [
                "--stdin-filepath",
                path.to_str().unwrap(),
                "--range-start",
                "36",
                "--range-end",
                "44"
            ]
        );
        assert!(requests(fixture).is_empty());
    });
}

#[gpui::test]
fn prettier_formats_without_a_ready_server_and_commits_an_active_mark(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let mut work = Workbench::new(&root, cx);
    work.write("package.json", DECLARED);
    local_tool(&root, "node", "exit 0");
    local_tool(
        &root,
        "prettier",
        "/bin/cat > prettier-input\nprintf 'let tiếnga = 1;\\n'",
    );
    work.update(|view, _, cx| {
        view.lsp_environment.path = root.join("node_modules/.bin").into();
        view.begin_folder_trust(root.join("support"), cx);
    });
    work.until("trust prompt did not appear", |work| {
        work.read(|view, _| view.trust_dialog_visible())
    });
    work.update(|view, _, cx| view.answer_folder_trust(true, cx));
    work.until("trust did not settle", |work| {
        work.read(|view, _| view.server_trust() == Some(true))
    });
    let id = open(&mut work, "a.ts", "let a=1;\n");
    assert!(!work.read(|view, _| view.action_context().server_ready));
    select(&mut work, 4, 4);
    work.mark("tiếng");
    work.keys("alt-cmd-l");
    wait_for_text(&mut work, id, "let tiếnga = 1;\n");
    assert_eq!(
        fs::read_to_string(root.join("prettier-input")).unwrap(),
        "let tiếnga=1;\n"
    );
    assert!(work.read(|view, _| view.composition().is_none()));
}

#[gpui::test]
fn prettier_discards_results_after_typing_or_a_new_composition(cx: &mut TestAppContext) {
    with_prettier(cx, |work, fixture| {
        work.write("package.json", DECLARED);
        local_tool(
            &fixture.root,
            "prettier",
            &format!(": > pending\nwhile [ ! -f release ]; do /bin/sleep .02; done\n{FORMAT}"),
        );
        let id = open(work, "a.ts", SOURCE);
        ready(work);
        for compose in [true, false] {
            work.keys("alt-cmd-l");
            work.until("Prettier did not run", |_| {
                fixture.root.join("pending").is_file()
            });
            if compose {
                work.mark("tiếng");
            } else {
                work.update(|view, _, cx| {
                    view.edit(EditCommand::Insert("// "), EditKind::Isolated, cx)
                });
            }
            work.write("release", "");
            wait_for_rejected_edit(work);
            let expected = if compose {
                SOURCE.to_owned()
            } else {
                format!("// {SOURCE}")
            };
            assert_eq!(work.text(id), expected);
            assert_eq!(work.read(|view, _| view.composition().is_some()), compose);
            if compose {
                work.keys("escape cmd-z");
                assert_eq!(work.text(id), SOURCE);
                work.update(|view, _, cx| {
                    view.code_quality.notice = None;
                    cx.notify();
                });
                fs::remove_file(fixture.root.join("pending")).unwrap();
                fs::remove_file(fixture.root.join("release")).unwrap();
            }
        }
        assert!(requests(fixture).is_empty());
    });
}

fn reaping_test(cx: &mut TestAppContext, quit: bool) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let next = root.join("next");
    let support = root.join("support");
    let project = root.join("project");
    fs::create_dir(&next).unwrap();
    fs::create_dir(&project).unwrap();
    tempest_project::TrustStore::load(support.clone())
        .trust(&project)
        .unwrap();
    fs::write(project.join("package.json"), DECLARED).unwrap();
    fs::write(project.join("a.ts"), SOURCE).unwrap();
    local_tool(&project, "node", "exit 0");
    local_tool(&project, "prettier", HOLD);
    cx.executor().allow_parking();
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
        theme_adapter::register_fonts(app);
        app.bind_keys(actions::key_bindings(app));
        project_switch::install(support.clone(), &project, |_| {}, app);
    });
    let window = cx.add_window(|window, cx| {
        let view = project_switch::build_root(
            window,
            cx,
            project.clone(),
            None,
            support,
            Ok(Default::default()),
        );
        view.update(cx, |view, cx| {
            view.lsp_environment.path = project.join("node_modules/.bin").into();
            view.open_document(project.join("a.ts"), cx);
            view.focus_editor(window, cx);
        });
        Root::new(view, window, cx)
    });
    let owner = window.root(cx).unwrap().read_with(cx, |root, _| {
        root.view()
            .clone()
            .downcast::<crate::foundation::Foundation>()
            .unwrap()
    });
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            view.documents_ready() && view.server_trust() == Some(true)
        })
    });
    visual.simulate_keystrokes("alt-cmd-l");
    let pids = project.join("pids");
    wait(cx, |_| {
        fs::read_to_string(&pids).is_ok_and(|pids| pids.ends_with('\n'))
    });
    let pids: Vec<i32> = fs::read_to_string(&pids)
        .unwrap()
        .split_whitespace()
        .map(|value| value.parse().unwrap())
        .collect();
    let [leader, child] = pids.as_slice() else {
        panic!("expected two PIDs")
    };
    assert!(process_group_alive(*leader));
    assert_eq!(unsafe { libc::getpgid(*child) }, *leader);
    if quit {
        visual.simulate_keystrokes("cmd-q");
        owner.read_with(cx, |view, _| {
            assert!(view.quit_started);
            assert!(
                !view.child_exits.is_empty(),
                "Cmd-Q did not take ownership of the exit"
            );
        });
        cx.quit();
    } else {
        visual.update(|window, cx| {
            owner.update(cx, |view, cx| {
                view.request_project_switch(next.clone(), window, cx)
            })
        });
        wait(cx, |cx| {
            visual.update(|window, cx| {
                let _ = window.draw(cx);
            });
            window.root(cx).unwrap().read_with(cx, |root, cx| {
                root.view()
                    .clone()
                    .downcast::<crate::foundation::Foundation>()
                    .unwrap()
                    .read(cx)
                    .project_root
                    .as_deref()
                    == Some(next.as_path())
            })
        });
    }
    assert!(
        !process_group_alive(*leader),
        "shutdown completed before the group was reaped"
    );
    assert_process_groups_stopped(&[*leader]);
}

fn wait(cx: &mut TestAppContext, mut condition: impl FnMut(&mut TestAppContext) -> bool) {
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        if condition(cx) {
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "editor did not reach expected state"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui::test]
fn quitting_during_a_prettier_run_kills_its_process_group(cx: &mut TestAppContext) {
    reaping_test(cx, true);
}

#[gpui::test]
fn switching_projects_during_a_prettier_run_kills_it(cx: &mut TestAppContext) {
    reaping_test(cx, false);
}

fn notice(work: &Workbench) -> Option<String> {
    work.read(|view, _| {
        view.code_quality
            .notice
            .as_ref()
            .map(|notice| notice.0.clone())
    })
}

#[gpui::test]
fn a_prettier_crash_leaves_the_buffer_unchanged_and_shows_a_notice(cx: &mut TestAppContext) {
    with_prettier(cx, |work, fixture| {
        work.write("package.json", DECLARED);
        local_tool(&fixture.root, "prettier", ": > prettier-ran\nkill -SEGV $$");
        let id = open(work, "a.ts", SOURCE);
        ready(work);
        work.keys("alt-cmd-l");
        work.until("the crashed Prettier run did not finish", |work| {
            notice(work).is_some()
        });
        assert!(fixture.root.join("prettier-ran").is_file());
        assert_eq!(work.text(id), SOURCE);
        assert!(work.read(|view, _| !view.documents.get(id).unwrap().history.can_undo()));
        assert!(requests(fixture).is_empty());
    });
}

#[gpui::test]
fn a_prettier_crash_without_stderr_names_what_happened(cx: &mut TestAppContext) {
    with_prettier(cx, |work, fixture| {
        work.write("package.json", DECLARED);
        local_tool(&fixture.root, "prettier", "kill -SEGV $$");
        open(work, "a.ts", SOURCE);
        ready(work);
        work.keys("alt-cmd-l");
        work.until("the crashed Prettier run did not finish", |work| {
            notice(work).is_some()
        });
        let reason = notice(work).unwrap();
        assert!(
            reason.contains("signal") || reason.contains("exited without output"),
            "unexpected crash notice: {reason:?}"
        );
    });
}

#[gpui::test]
fn action_context_keeps_prettier_cached_until_a_package_watch_event(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let mut work = Workbench::new(&root, cx);
    work.write("package.json", DECLARED);
    open(&mut work, "a.ts", SOURCE);
    work.until("Prettier declaration did not become available", |work| {
        work.read(|view, _| view.action_context().can_reformat)
    });
    fs::remove_file(root.join("package.json")).unwrap();
    assert!(
        work.read(|view, _| view.action_context().can_reformat),
        "building the action context reread the manifest"
    );
    work.update(|view, _, cx| {
        view.project.as_ref().unwrap().update(cx, |tree, cx| {
            tree.handle_watch_event(
                Ok(tempest_project::ProjectEvent::Changes(vec![
                    tempest_project::ProjectChange {
                        path: "package.json".into(),
                        kind: tempest_project::ChangeKind::Changed,
                    },
                ])),
                cx,
            );
        });
    });
    work.until("watch event did not clear the declaration", |work| {
        work.read(|view, _| !view.action_context().can_reformat)
    });
}

#[gpui::test]
fn saving_package_json_refreshes_the_prettier_declaration_for_open_tabs(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let mut work = Workbench::new(&root, cx);
    let manifest = work.write("package.json", "{}");
    let script = work.write("a.ts", SOURCE);
    work.open(&script);
    assert!(!work.read(|view, _| view.action_context().can_reformat));
    work.open(&manifest);
    work.keys("cmd-a");
    work.update(|view, _, cx| view.edit(EditCommand::Insert(DECLARED), EditKind::Isolated, cx));
    work.keys("cmd-s");
    work.until("edited declaration did not save", |_| {
        fs::read_to_string(&manifest).unwrap() == DECLARED
    });
    work.open(&script);
    work.until("save did not refresh the Prettier declaration", |work| {
        work.read(|view, _| view.action_context().can_reformat)
    });
}

#[gpui::test]
fn prettier_selection_drops_a_rewrite_that_extends_past_the_selection(cx: &mut TestAppContext) {
    with_prettier(cx, |work, fixture| {
        pinned_prettier(work, fixture);
        let source = "const first={a:1,b:2};\n";
        let id = open(work, "a.ts", source);
        let start = source.find('1').unwrap();
        let result = work.update(|view, _, cx| view.format_edit(id, Some(start..start + 1), cx).0);
        let mut result = Box::pin(result);
        work.until("the Prettier range request did not complete", |_| {
            use std::future::Future;
            use std::task::{Context, Poll, Waker};
            let Poll::Ready(edit) = result
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
            else {
                return false;
            };
            assert!(
                edit.unwrap().changes.is_empty(),
                "edit escaped the selection"
            );
            true
        });
        assert_eq!(work.text(id), source);
    });
}

#[gpui::test]
fn prettier_line_ending_and_text_are_saved_and_undone_together(cx: &mut TestAppContext) {
    with_prettier(cx, |work, fixture| {
        pinned_prettier(work, fixture);
        work.write(".prettierrc", r#"{"endOfLine":"lf"}"#);
        let source = "const answer={value:42};\r\n";
        let expected = "const answer = { value: 42 };\n";
        let id = open(work, "a.ts", source);
        ready(work);
        work.keys("alt-cmd-l");
        work.until("Prettier did not change the text", |work| {
            work.text(id).replace("\r\n", "\n") == expected
        });
        assert_eq!(work.text(id), expected);
        work.keys("cmd-s");
        work.until("save did not write Prettier's line ending", |work| {
            fs::read_to_string(work.root.join("a.ts")).unwrap() == expected
        });
        work.keys("cmd-z");
        assert_eq!(work.text(id), source);
        work.keys("shift-cmd-z");
        assert_eq!(work.text(id), expected);
    });
}

#[gpui::test]
fn prettier_on_save_can_change_only_the_line_ending(cx: &mut TestAppContext) {
    with_prettier(cx, |work, fixture| {
        pinned_prettier(work, fixture);
        work.write(".prettierrc", r#"{"endOfLine":"lf"}"#);
        let source = "const answer = { value: 42 };\r\n";
        let id = open(work, "a.ts", source);
        ready(work);
        work.update(|view, _, _| view.settings.actions_on_save_reformat = true);
        work.keys("cmd-s");
        let expected = source.replace("\r\n", "\n");
        work.until("save discarded the line-ending-only edit", |work| {
            fs::read_to_string(work.root.join("a.ts")).unwrap() == expected
        });
        assert_eq!(work.text(id), expected);
        let language_server_has_current_version = |work: &Workbench| {
            work.read(|view, _| {
                let doc = view.documents.get(id).unwrap();
                view.lsp_versions.iter().any(|((_, key), (version, _))| {
                    doc.key() == Some(key) && *version == doc.version
                })
            })
        };
        work.until(
            "the language server did not acknowledge the line-ending edit",
            language_server_has_current_version,
        );
        work.keys("cmd-z");
        assert_eq!(work.text(id), source);
        work.until(
            "the language server did not acknowledge undoing the line-ending edit",
            language_server_has_current_version,
        );
    });
}

#[gpui::test]
fn a_hung_prettier_times_out_leaves_the_buffer_unchanged_and_is_reaped(cx: &mut TestAppContext) {
    with_prettier(cx, |work, fixture| {
        work.write("package.json", DECLARED);
        local_tool(&fixture.root, "prettier", HOLD);
        let id = open(work, "a.ts", SOURCE);
        ready(work);
        let started = Instant::now();
        work.keys("alt-cmd-l");
        let pids = fixture.root.join("pids");
        work.until("Prettier did not start", |_| {
            fs::read_to_string(&pids).is_ok_and(|pids| pids.ends_with('\n'))
        });
        let leader: i32 = fs::read_to_string(&pids)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        // The process limit is ten seconds of wall time.
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            work.settle();
            if notice(work).is_some() {
                break;
            }
            assert!(Instant::now() < deadline, "Prettier never timed out");
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(started.elapsed() >= Duration::from_secs(9));
        assert_eq!(notice(work).unwrap(), "Tool timed out");
        assert_eq!(work.text(id), SOURCE);
        assert!(work.read(|view, _| !view.documents.get(id).unwrap().history.can_undo()));
        assert_process_groups_stopped(&[leader]);
    });
}

const ARGS: &str = "printf '%s\\n' \"$@\" > args\n/bin/cat > prettier-input\n";

fn range_args(work: &Workbench) -> Vec<String> {
    fs::read_to_string(work.root.join("args"))
        .unwrap()
        .lines()
        .skip(2)
        .map(str::to_owned)
        .collect()
}

#[gpui::test]
fn a_non_bmp_character_inside_a_prettier_selection_is_counted_in_utf16(cx: &mut TestAppContext) {
    with_prettier(cx, |work, fixture| {
        work.write("package.json", DECLARED);
        local_tool(
            &fixture.root,
            "prettier",
            &format!("{ARGS}printf \"let a = '🦀';\\nlet b=3;\\n\""),
        );
        let id = open(work, "a.ts", "let a='🦀';\nlet b=3;\n");
        ready(work);
        select(work, 0, "let a='🦀';".len());
        work.keys("alt-cmd-l");
        wait_for_text(work, id, "let a = '🦀';\nlet b=3;\n");
        assert_eq!(
            range_args(work),
            ["--range-start", "0", "--range-end", "11"]
        );
        work.keys("cmd-z");
        assert_eq!(work.text(id), "let a='🦀';\nlet b=3;\n");
    });
}

#[gpui::test]
fn a_crlf_prettier_selection_at_the_end_of_the_file_ends_at_the_stdin_length(
    cx: &mut TestAppContext,
) {
    with_prettier(cx, |work, fixture| {
        work.write("package.json", DECLARED);
        local_tool(
            &fixture.root,
            "prettier",
            &format!("{ARGS}printf 'let a=1;\\r\\nlet b = 3;'"),
        );
        let source = "let a=1;\r\nlet b=3;";
        let id = open(work, "a.ts", source);
        ready(work);
        select(work, 9, 17);
        work.keys("alt-cmd-l");
        wait_for_text(work, id, "let a=1;\r\nlet b = 3;");
        assert_eq!(
            range_args(work),
            ["--range-start", "10", "--range-end", "18"]
        );
        assert_eq!(
            fs::read_to_string(work.root.join("prettier-input")).unwrap(),
            source
        );
    });
}

#[gpui::test]
fn an_empty_file_through_prettier_is_unchanged_without_a_notice(cx: &mut TestAppContext) {
    with_prettier(cx, |work, fixture| {
        work.write("package.json", DECLARED);
        local_tool(
            &fixture.root,
            "prettier",
            &format!("{ARGS}: > prettier-ran"),
        );
        let id = open(work, "empty.ts", "");
        ready(work);
        let (done, completed) = std::sync::mpsc::channel();
        work.update(|view, _, cx| {
            let (task, _) = view.format_edit(id, None, cx);
            cx.spawn(async move |view, cx| {
                let result = task.await.and_then(|edit| {
                    view.update(cx, |view, cx| view.apply_quality_edit(id, edit, cx))
                        .expect("editor stayed open")
                });
                done.send(result.map_err(|error| format!("{error:?}")))
                    .unwrap();
            })
            .detach();
        });
        let mut outcome = None;
        work.until("the empty file did not complete", |_| {
            outcome = completed.try_recv().ok();
            outcome.is_some()
        });
        assert_eq!(outcome.unwrap(), Ok(false));
        assert!(fixture.root.join("prettier-ran").is_file());
        assert_eq!(
            fs::read_to_string(work.root.join("prettier-input")).unwrap(),
            ""
        );
        assert_eq!(work.text(id), "");
        assert!(notice(work).is_none());
    });
}

#[gpui::test]
fn a_declared_prettier_never_runs_for_unsupported_languages(cx: &mut TestAppContext) {
    with_prettier(cx, |work, fixture| {
        work.write("package.json", DECLARED);
        local_tool(&fixture.root, "prettier", FORMAT);
        for (name, text) in [("style.css", "a{color:red}\n"), ("notes.md", "#  Title\n")] {
            let id = open(work, name, text);
            assert!(
                !work.read(|view, _| view.action_context().can_reformat),
                "{name} enabled Reformat Code"
            );
            work.keys("alt-cmd-l");
            work.settle();
            assert_eq!(work.text(id), text);
        }
        assert!(!fixture.root.join("prettier-ran").exists());
    });
}
