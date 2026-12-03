use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
};

use gpui::TestAppContext;
use tempest_process::ExitStatus;
use tempest_project::{ChangeKind, ProjectChange, ProjectEvent};
use tempest_watchers::{Problem, RuleFile, WatcherEvent};

use crate::{
    file_watchers::{CONFIG_PATH, Update},
    refactor_test_support::Workbench,
    state::{
        diagnostics::Underline,
        dialog::Choice,
        dock::ToolWindowId,
        file_watchers::SERVER,
        problems_window::{ProblemNode, Tab},
        runs::{Identity, State},
        trust::FolderTrust,
    },
};

const INPUT: &str = "styles/app.scss";

struct Fixture {
    _dir: tempfile::TempDir,
    support: PathBuf,
    spelling: PathBuf,
    work: Workbench,
}

impl Fixture {
    fn new(cx: &mut TestAppContext, program: &str, live: bool, linked: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        let support = dir.path().join("support");
        fs::create_dir_all(root.join(".tempest")).unwrap();
        fs::create_dir_all(root.join("styles")).unwrap();
        fs::write(root.join(INPUT), ".b {\n  width: 1px;\n}\n").unwrap();
        fs::write(root.join(CONFIG_PATH), serde_json::json!({
            "watchers": [
                {"name": "Check", "program": program, "files": ["styles/*.scss"], "debounce_ms": 0},
                {"name": "Other", "program": "/usr/bin/true", "files": ["other/*.scss"]}
            ],
        }).to_string()).unwrap();
        let spelling = if linked {
            let link = dir.path().join("linked-project");
            symlink(&root, &link).unwrap();
            link
        } else {
            root
        };
        if live {
            cx.executor().allow_parking();
        }
        let mut work = Workbench::new(&spelling, cx);
        let root = work.root.clone();
        work.update(|view, _, cx| {
            if !live {
                view.prepare_frameworks_scene_driver();
            }
            let (trust, result) = FolderTrust::load(spelling.clone(), support.clone()).persist();
            result.unwrap();
            view.folder_trust = Some(trust);
            if !live {
                let rules = RuleFile::load(&root).unwrap().rules().to_vec();
                view.apply_watcher_update(&root, Update::Rules(Ok(rules)), cx);
            }
            cx.notify();
        });
        work.until("watcher rules did not load", |work| {
            work.read(|view, _| {
                view.file_watchers.state.rules.len() == 2
                    && (!live || view.file_watchers.engine_running())
            })
        });
        Self {
            _dir: dir,
            support,
            spelling,
            work,
        }
    }

    fn send(&mut self, event: WatcherEvent) {
        let root = self.work.root.clone();
        self.work
            .update(|view, _, cx| view.apply_watcher_update(&root, Update::Event(event), cx));
        self.work.settle();
    }

    fn change(&mut self, path: &str) {
        self.work.update(|view, _, _| {
            view.file_watchers_project_event(ProjectEvent::Changes(vec![ProjectChange {
                path: PathBuf::from(path),
                kind: ChangeKind::Changed,
            }]));
        });
    }

    fn start(&mut self) {
        self.send(WatcherEvent::Started {
            rule: "Check".into(),
            file: None,
            paths: vec![PathBuf::from(INPUT)],
        });
    }

    fn finish(&mut self, rule: &str, code: i32, problems: Vec<Problem>) {
        self.send(WatcherEvent::Finished {
            rule: rule.into(),
            status: Some(ExitStatus::Code(code)),
            problems,
        });
    }

    fn menu(&mut self, row: usize) -> (String, bool) {
        self.work.read(|view, _| {
            assert!(view.watcher_status_menu_visible());
            let row = &view.menu.as_ref().unwrap().state.levels[0].rows[row];
            (row.title().into(), row.enabled)
        })
    }
}

fn label(work: &Workbench) -> Option<String> {
    work.read(|view, _| view.watcher_status_label())
}

fn problem(path: &Path, message: &str) -> Problem {
    Problem {
        path: path.to_owned(),
        line: 2,
        column: Some(3),
        message: message.into(),
    }
}

#[gpui::test]
fn the_widget_is_absent_while_everything_passes(cx: &mut TestAppContext) {
    let mut fixture = Fixture::new(cx, "/usr/bin/true", false, false);
    fixture.start();
    assert!(fixture.work.bounds("file-watchers-status").is_none());
    fixture.finish("Check", 0, vec![]);
    assert!(label(&fixture.work).is_none());
    assert!(fixture.work.bounds("file-watchers-status").is_none());
}

#[gpui::test]
fn a_failed_run_shows_the_count(cx: &mut TestAppContext) {
    let mut fixture = Fixture::new(cx, "/usr/bin/true", false, false);
    fixture.start();
    fixture.finish("Check", 2, vec![]);
    assert_eq!(
        label(&fixture.work).as_deref(),
        Some("File Watchers · 1 failed")
    );
    assert!(fixture.work.bounds("file-watchers-status").is_some());
    fixture.finish("Other", 1, vec![]);
    assert_eq!(
        label(&fixture.work).as_deref(),
        Some("File Watchers · 2 failed")
    );
    fixture.work.click("file-watchers-status");
    assert_eq!(fixture.menu(0), ("Check · Exited 2".into(), false));
    fixture.finish("Other", 0, vec![]);
    fixture.finish("Check", 0, vec![]);
    assert!(fixture.work.bounds("file-watchers-status").is_none());
}

#[gpui::test]
fn a_disabled_rule_offers_re_enable_and_it_clears(cx: &mut TestAppContext) {
    let mut fixture = Fixture::new(cx, "tools/check", true, false);
    fixture.change(INPUT);
    fixture
        .work
        .until("the engine did not disable the missing program", |work| {
            label(work).as_deref() == Some("File Watchers · 1 disabled")
        });
    fixture.work.click("file-watchers-status");
    assert_eq!(fixture.menu(0), ("Check · Program not found".into(), false));
    assert_eq!(fixture.menu(1), ("Show output".into(), true));
    assert_eq!(fixture.menu(2), ("Re-enable".into(), true));
    fs::create_dir_all(fixture.work.root.join("tools")).unwrap();
    symlink("/usr/bin/true", fixture.work.root.join("tools/check")).unwrap();
    fixture.work.click("menu-row-0-2");
    assert!(label(&fixture.work).is_none());
    fixture.change(INPUT);
    fixture
        .work
        .until("the re-enabled rule did not run", |work| {
            work.read(|view, _| {
                view.runs.model.entries().iter().any(|run| {
                    run.identity == Identity::Watcher("Check".into())
                        && run.state == State::Exited(ExitStatus::Code(0))
                })
            })
        });
}

#[gpui::test]
fn show_output_focuses_the_rule_tab(cx: &mut TestAppContext) {
    let mut fixture = Fixture::new(cx, "/usr/bin/true", false, false);
    fixture.start();
    fixture.finish("Check", 1, vec![]);
    fixture
        .work
        .update(|view, window, cx| view.toggle_tool_window(ToolWindowId::Run, window, cx));
    fixture.work.settle();
    assert!(
        !fixture
            .work
            .read(|view, _| view.dock.showing(ToolWindowId::Run))
    );
    fixture.work.click("file-watchers-status");
    fixture.work.click("menu-row-0-1");
    fixture.work.read(|view, _| {
        assert!(view.dock.showing(ToolWindowId::Run));
        assert!(view.tool_window_focused(ToolWindowId::Run));
        assert_eq!(
            view.runs.model.current().unwrap().identity,
            Identity::Watcher("Check".into())
        );
    });
}

#[gpui::test]
fn a_config_reload_error_is_shown_with_line_and_column(cx: &mut TestAppContext) {
    let mut fixture = Fixture::new(cx, "/usr/bin/true", true, false);
    fs::write(
        fixture.work.root.join(CONFIG_PATH),
        "{\n  \"watchers\": +\n}",
    )
    .unwrap();
    fixture.change(CONFIG_PATH);
    fixture
        .work
        .until("config error did not reach the status bar", |work| {
            label(work).as_deref() == Some("File Watchers · config error")
        });
    fixture.work.click("file-watchers-status");
    let (line, enabled) = fixture.menu(0);
    assert!(line.starts_with(".tempest/watchers.json:2:"));
    assert!(line.split(':').nth(2).unwrap().parse::<usize>().is_ok());
    assert!(!enabled);
    assert!(
        fixture
            .work
            .read(|view, _| view.dialog.is_none() && view.file_watchers.state.rules.len() == 2)
    );
    fixture.work.click("menu-row-0-2");
    assert!(fixture.work.bounds("settings-file-watchers-page").is_some());
    assert!(fixture.work.bounds("watcher-settings-error").is_some());
}

#[gpui::test]
fn power_save_shows_paused(cx: &mut TestAppContext) {
    let mut fixture = Fixture::new(cx, "/usr/bin/true", false, false);
    fixture
        .work
        .update(|view, _, cx| view.set_power_save(true, cx));
    fixture.work.settle();
    assert_eq!(
        label(&fixture.work).as_deref(),
        Some("File Watchers · paused")
    );
    fixture.work.click("file-watchers-status");
    assert_eq!(fixture.menu(0), ("Paused by Power Save Mode".into(), false));
    fixture
        .work
        .update(|view, _, cx| view.set_power_save(false, cx));
    fixture.work.settle();
    assert!(fixture.work.bounds("file-watchers-status").is_none());
}

#[gpui::test]
fn parsed_problems_reach_the_problems_window_and_the_editor(cx: &mut TestAppContext) {
    let mut fixture = Fixture::new(cx, "tools/check", true, false);
    let tool = fixture.work.root.join("tools/check");
    fs::create_dir_all(tool.parent().unwrap()).unwrap();
    fs::write(
        &tool,
        "#!/bin/sh\nprintf '%s:2:3: Expected width\\n' \"$1\"\nexit 1\n",
    )
    .unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    let config = fixture.work.root.join(CONFIG_PATH);
    let mut source: serde_json::Value =
        serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
    let rule = &mut source["watchers"][0];
    rule["args"] = serde_json::json!(["$FilePath$"]);
    rule["output_filter"] = serde_json::json!("$FILE_PATH$:$LINE$:$COLUMN$: $MESSAGE$");
    fs::write(config, source.to_string()).unwrap();
    fixture.change(CONFIG_PATH);
    fixture
        .work
        .until("rule did not load its output filter", |work| {
            work.read(|view, _| view.file_watchers.state.rules[0].output_filter.is_some())
        });
    fixture.change(INPUT);
    fixture.work.until("tool output was not parsed", |work| {
        work.read(|view, _| view.file_watchers.state.problems.contains_key("Check"))
    });
    fixture.work.open(&fixture.work.root.join(INPUT));
    fixture
        .work
        .update(|view, window, cx| view.toggle_tool_window(ToolWindowId::Problems, window, cx));
    fixture.work.settle();
    fixture.work.read(|view, _| {
        let doc = view.documents.active().unwrap();
        let entry = doc
            .diagnostics
            .entries
            .iter()
            .find(|entry| entry.server == SERVER)
            .unwrap();
        assert_eq!(entry.range, 7..8);
        assert_eq!(entry.message, "Expected width");
        let tree = view.problems_window.model.tree();
        assert!(tree.rows().iter().any(|row| matches!(
            tree.get(&row.key), Some(ProblemNode::Problem(problem)) if problem.diagnostic == *entry
        )));
    });
}

#[gpui::test]
fn a_clean_run_clears_that_rules_problems(cx: &mut TestAppContext) {
    let mut fixture = Fixture::new(cx, "/usr/bin/true", false, false);
    let path = fixture.work.root.join(INPUT);
    fixture.work.open(&path);
    fixture.finish("Check", 1, vec![problem(&path, "Check problem")]);
    fixture.finish("Other", 1, vec![problem(&path, "Other problem")]);
    fixture.finish("Check", 0, vec![]);
    fixture.work.read(|view, _| {
        let doc = view.documents.active().unwrap();
        let messages: Vec<_> = doc
            .diagnostics
            .entries
            .iter()
            .filter(|entry| entry.server == SERVER)
            .map(|entry| entry.message.as_str())
            .collect();
        assert_eq!(messages, ["Other problem"]);
    });
    let root = fixture.work.root.clone();
    fixture
        .work
        .update(|view, _, cx| view.apply_watcher_update(&root, Update::Rules(Ok(vec![])), cx));
    fixture.work.settle();
    assert!(fixture.work.read(|view, _| {
        view.documents
            .active()
            .unwrap()
            .diagnostics
            .entries
            .iter()
            .all(|entry| entry.server != SERVER)
    }));
}

#[gpui::test]
fn problem_paths_are_relative_under_a_symlinked_root(cx: &mut TestAppContext) {
    let mut fixture = Fixture::new(cx, "/bin/sh", true, true);
    fixture.work.open(&fixture.work.root.join(INPUT));
    let config = fixture.work.root.join(CONFIG_PATH);
    let mut source: serde_json::Value =
        serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
    let rule = &mut source["watchers"][0];
    rule["args"] = serde_json::json!([
        "-c",
        "printf '%s:2:3: Expected width\\n' \"$1\"",
        "--",
        fixture.spelling.join(INPUT)
    ]);
    rule["output_filter"] = serde_json::json!("$FILE_PATH$:$LINE$:$COLUMN$: $MESSAGE$");
    fs::write(config, source.to_string()).unwrap();
    fixture.change(CONFIG_PATH);
    fixture
        .work
        .until("rule did not load its output filter", |work| {
            work.read(|view, _| view.file_watchers.state.rules[0].output_filter.is_some())
        });
    fixture.change(INPUT);
    fixture.work.until("tool output was not parsed", |work| {
        work.read(|view, _| view.file_watchers.state.problems.contains_key("Check"))
    });
    fixture.work.update(|view, window, cx| {
        view.toggle_tool_window(ToolWindowId::Problems, window, cx);
        view.problems_window.model.tab = Tab::Project;
        cx.notify();
    });
    fixture.work.settle();
    fixture.work.read(|view, _| {
        let tree = view.problems_window.model.tree();
        assert!(tree.rows().iter().any(|row| matches!(
            tree.get(&row.key), Some(ProblemNode::File { label, .. }) if label == INPUT
        )));
        assert!(view.diagnostic_targets.iter().any(|target| {
            target.diagnostic.server == SERVER
                && target.diagnostic.range == (7..8)
                && target.diagnostic.severity.decoration_style() == Underline::Wavy
                && target.bounds.width > 0.
        }));
    });
}

#[gpui::test]
fn refused_raises_one_notice_and_stops_the_engine(cx: &mut TestAppContext) {
    let mut fixture = Fixture::new(cx, "/usr/bin/true", true, false);
    fs::write(fixture.support.join("trust.json"), "[]").unwrap();
    fixture.change(INPUT);
    fixture.work.until(
        "revocation did not stop the engine and show the notice",
        |work| {
            work.read(|view, _| {
                !view.file_watchers.engine_running()
                    && view
                        .dialog
                        .as_ref()
                        .is_some_and(|dialog| dialog.title == "File Watchers stopped")
            })
        },
    );
    fixture
        .work
        .update(|view, _, cx| view.respond_dialog(Choice::Ok, cx));
    fixture.send(WatcherEvent::Refused {
        rule: "Other".into(),
    });
    fixture.work.read(|view, _| {
        assert!(view.dialog.is_none());
        assert!(!view.watcher_folder_trusted());
        assert!(!view.file_watchers.engine_running());
    });
}

#[gpui::test]
fn a_failing_tool_never_opens_a_dialog(cx: &mut TestAppContext) {
    let mut fixture = Fixture::new(cx, "/usr/bin/false", true, false);
    fixture.change(INPUT);
    fixture.work.until("the tool did not fail", |work| {
        label(work).as_deref() == Some("File Watchers · 1 failed")
    });
    assert!(
        fixture
            .work
            .read(|view, _| view.dialog.is_none() && view.dock.showing(ToolWindowId::Run))
    );
}

#[test]
fn the_watcher_problem_source_id_is_unique() {
    use crate::state::{
        analysis::SYNTAX_SERVER, eslint::ESLINT_SERVER, json::JSON_SERVER, stylelint,
        tailwind_unknown,
    };
    for reserved in [
        ESLINT_SERVER,
        JSON_SERVER,
        SYNTAX_SERVER,
        stylelint::SERVER,
        tailwind_unknown::SERVER,
    ] {
        assert_ne!(SERVER, reserved);
    }
    let state = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/state");
    let allocations: Vec<_> = fs::read_dir(state)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "rs"))
        .flat_map(|path| {
            let source: String = fs::read_to_string(&path)
                .unwrap()
                .split_whitespace()
                .collect();
            source
                .matches("ServerId(u64::MAX-5)")
                .map(|_| path.file_name().unwrap().to_owned())
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(allocations, ["file_watchers.rs"]);
}
