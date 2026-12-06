use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

use gpui::{TestAppContext, prelude::*};
use serde_json::Value;
use tempest_lsp::{
    lifecycle::State,
    python::{EXECUTABLE, TRUST_REQUIRED},
    web::ServerKind,
};

use crate::{
    foundation::Foundation,
    python_test_support::{python_environment, write_python_tool},
    refactor_test_support::Workbench,
    state::{
        dock::ToolWindowId,
        lsp::{Command, tests::process_group_alive},
        problems_window::ProblemNode,
        tooltip::Rect,
    },
};

const FAKE_SERVER: &[u8] = include_bytes!("python_lsp/fake-python-server.py");
const MAIN: &str = "from models import Model\nvalue = Model\nFAKE_ERROR\n";
const MODEL: &str = include_str!("../../../fixtures/python-sample/src/app/models.py");
const RUFF_MAIN: &str = "import os\n\nx=1\nFAKE_ERROR\n";

pub(crate) struct PythonWorkbench {
    pub(crate) work: Workbench,
    path: PathBuf,
    interpreter: PathBuf,
    temp: tempfile::TempDir,
}

impl PythonWorkbench {
    pub(crate) fn new(
        cx: &mut TestAppContext,
        location: Option<&str>,
        trusted: bool,
        aliased: bool,
    ) -> Self {
        cx.executor().allow_parking();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        let path = temp.path().join("bin");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&path).unwrap();
        let environment = python_environment(&root);
        let interpreter = environment.join("python");
        if let Some(location) = location {
            let directory = if location == "env" {
                &environment
            } else {
                &path
            };
            write_python_tool(directory, EXECUTABLE, FAKE_SERVER);
        }
        fs::write(root.join("main.py"), MAIN).unwrap();
        fs::write(root.join("models.py"), MODEL).unwrap();
        let opened = if aliased {
            let link = temp.path().join("linked");
            symlink(&root, &link).unwrap();
            link
        } else {
            root
        };
        let mut work = Workbench::new(&opened, cx);
        let support = temp.path().join("support");
        work.visual
            .update(|_, cx| crate::project_switch::install(support.clone(), &opened, |_| {}, cx));
        work.update(|view, window, cx| {
            window.activate_window();
            view.config_directory = Some(support.clone());
            view.lsp_environment.path = path.as_os_str().to_owned();
            view.settings.eslint_enabled = false;
            view.settings.project_errors = false;
            view.begin_folder_trust(support, cx);
        });
        work.until("folder trust prompt did not open", |work| {
            work.read(|view, _| view.trust_dialog_visible())
        });
        work.update(|view, _, cx| view.answer_folder_trust(trusted, cx));
        work.until("folder trust answer did not settle", |work| {
            work.read(|view, _| view.python_trust() == Some(trusted))
        });
        Self {
            work,
            path,
            interpreter,
            temp,
        }
    }

    pub(crate) fn open_main(&mut self) {
        self.open("main.py");
    }

    pub(crate) fn open(&mut self, name: &str) {
        self.work.open(&self.work.root.join(name));
    }

    pub(crate) fn ready(&mut self) {
        self.work
            .until("Python session did not attach and publish", |work| {
                work.read(|view, _| view.web_lsp_settled())
            });
    }

    pub(crate) fn traffic(&self) -> Vec<Value> {
        crate::lsp_trace::complete_records(
            &fs::read(self.work.root.join("traffic.jsonl")).unwrap_or_default(),
        )
        .collect()
    }

    pub(crate) fn install_ruff(&self) -> PathBuf {
        write_python_tool(self.interpreter.parent().unwrap(), "ruff", FAKE_SERVER)
    }

    pub(crate) fn ruff_ready(&mut self) {
        self.work.until("Ruff did not publish F401", |work| {
            work.read(|view, _| {
                view.active_diagnostic_codes()
                    .iter()
                    .any(|code| code == "F401")
            })
        });
    }

    pub(crate) fn ruff_traffic(&self) -> Vec<Value> {
        crate::lsp_trace::complete_records(
            &fs::read(self.work.root.join("ruff-traffic.jsonl")).unwrap_or_default(),
        )
        .collect()
    }

    fn metadata(&self) -> Value {
        metadata(&self.work.root).unwrap()
    }

    fn configuration(&mut self, interpreter: &Path) {
        self.work.until(
            "configured interpreter did not reach basedpyright",
            |work| {
                fs::read(work.root.join("configuration.json"))
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                    .is_some_and(|value| {
                        let value_path = value[2]["pythonPath"].as_str().map(Path::new);
                        value_path.is_some_and(|received| {
                            received.file_name() == interpreter.file_name()
                                && received
                                    .parent()
                                    .and_then(Path::parent)
                                    .and_then(Path::file_name)
                                    == interpreter
                                        .parent()
                                        .and_then(Path::parent)
                                        .and_then(Path::file_name)
                        })
                    })
            },
        );
    }
}

fn metadata(root: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(root.join("server.json")).ok()?).ok()
}

fn pid(record: &Value, key: &str) -> i32 {
    record[key].as_i64().unwrap() as i32
}

fn assert_stopped(record: &Value) {
    assert!(!process_group_alive(pid(record, "pid")));
    for name in ["child_pid", "grandchild_pid"] {
        let pid = pid(record, name);
        assert_ne!(
            unsafe { libc::getpgid(pid) },
            record["pid"].as_i64().unwrap() as i32
        );
    }
}

fn server_is(view: &Foundation, state: impl FnOnce(&State) -> bool) -> bool {
    view.web_server_state(ServerKind::Python).is_some_and(state)
}

#[gpui::test]
fn a_python_document_attaches_and_its_diagnostics_reach_problems(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, Some("env"), true, false);
    fixture.open_main();
    fixture.ready();
    fixture.configuration(&fixture.interpreter.clone());
    fixture.work.update(|view, window, cx| {
        assert_eq!(view.active_diagnostic_codes(), ["reportArgumentType"]);
        view.toggle_tool_window(ToolWindowId::Problems, window, cx);
    });
    fixture.work.read(|view, _| {
        let tree = view.problems_window.model.tree();
        assert!(tree.rows().iter().any(|row| matches!(
            tree.get(&row.key),
            Some(ProblemNode::Problem(problem)) if problem.diagnostic.message == "Fake Python type error"
        )));
    });
    let messages = fixture.traffic();
    assert!(
        messages
            .iter()
            .any(|message| message["method"] == "textDocument/didOpen"
                && message["params"]["textDocument"]["languageId"] == "python")
    );
    let configuration: Value =
        serde_json::from_slice(&fs::read(fixture.work.root.join("configuration.json")).unwrap())
            .unwrap();
    assert_eq!(configuration[0]["analysis"], configuration[1]);
    assert_eq!(configuration[1]["diagnosticMode"], "openFilesOnly");
    assert_eq!(configuration[1]["typeCheckingMode"], "standard");
    assert_eq!(
        configuration[1]["diagnosticSeverityOverrides"]["reportUnusedImport"],
        "none"
    );
    assert!(
        messages
            .iter()
            .any(|message| message["method"] == "workspace/didChangeConfiguration")
    );
    cx.quit();
}

#[gpui::test]
fn completion_and_hover_come_from_the_python_server(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, Some("env"), true, false);
    fixture.open_main();
    fixture.ready();
    fixture.work.update(|view, _, cx| {
        view.select_at(MAIN.find("value").unwrap(), false, false, cx);
        assert!(view.trigger_completion(cx));
    });
    crate::web_completion_tests::until_frame(
        &mut fixture.work,
        "the Python completion did not show",
        |work| work.read(|view, _| view.json_completion_ready("Model", false)),
    );
    fixture.work.update(|view, _, cx| {
        view.close_completion();
        assert!(view.show_hover(cx));
    });
    fixture.work.until("the Python hover did not show", |work| {
        work.read(|view, _| {
            view.hover_documentation
                .documentation
                .as_ref()
                .is_some_and(|doc| format!("{:?}", doc.model.blocks).contains("class Model"))
        })
    });
    assert!(
        fixture
            .traffic()
            .iter()
            .any(|message| message["method"] == "textDocument/hover")
    );
    cx.quit();
}

#[gpui::test]
fn a_typescript_document_never_reaches_the_python_session(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, Some("env"), true, false);
    fixture.work.write("script.ts", "export const ts = 1;\n");
    fixture.open("script.ts");
    assert!(
        fixture
            .work
            .read(|view, _| view.web_server_state(ServerKind::Python).is_none())
    );
    fixture.open_main();
    fixture.ready();
    fixture.open("script.ts");
    let method = "tempest/test-queue-drained";
    fixture.work.update(|view, _, cx| {
        view.sync_language_server(cx);
        let (server, connection, _) = view.web_ready_session(ServerKind::Python).unwrap();
        server.send(Command::Notify {
            method,
            params: Value::Null,
            generation: connection.generation,
        });
    });
    fixture.work.until(
        "Python session did not drain the document updates",
        |work| {
            crate::lsp_trace::complete_records(&fs::read(work.root.join("traffic.jsonl")).unwrap())
                .any(|message| message["method"] == method)
        },
    );
    assert!(
        fixture
            .traffic()
            .iter()
            .filter(|message| message["method"] == "textDocument/didOpen")
            .all(|message| { message["params"]["textDocument"]["languageId"] == "python" })
    );
    cx.quit();
}

#[gpui::test]
fn the_server_falls_back_to_path(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, Some("path"), true, false);
    fixture.open_main();
    fixture.ready();
    let command = fixture.metadata()["argv"][0].as_str().unwrap().to_owned();
    assert_eq!(
        Path::new(&command).canonicalize().unwrap(),
        fixture.path.join(EXECUTABLE).canonicalize().unwrap()
    );
    cx.quit();
}

#[gpui::test]
fn nothing_installed_shows_the_hint_with_copy(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, None, true, false);
    fixture.work.write("uv.lock", "");
    fixture.open_main();
    fixture
        .work
        .until("the missing server status did not show", |work| {
            work.read(|view, _| {
                view.python_status_label()
                    .is_some_and(|label| label.ends_with("server not installed"))
            })
        });
    fixture.work.update(|view, window, cx| {
        view.toggle_python_interpreter_menu(
            Rect {
                x: 0.,
                y: 30.,
                width: 1.,
                height: 1.,
            },
            cx,
        );
        let menu = view.menu.as_mut().unwrap();
        assert!(
            menu.state.levels[0]
                .rows
                .iter()
                .any(|row| row.title() == "Restart Python Language Servers" && !row.enabled)
        );
        assert!(
            menu.state.levels[0]
                .rows
                .iter()
                .any(|row| row.title() == "uv add --dev basedpyright")
        );
        let index = menu.state.levels[0]
            .rows
            .iter()
            .position(|row| row.title() == "Copy")
            .unwrap();
        let effect = menu.state.activate(0, index);
        view.menu_effect(effect, window, cx);
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("uv add --dev basedpyright")
        );
    });
    cx.quit();
}

#[gpui::test]
fn an_untrusted_folder_starts_neither_the_environment_nor_path_server(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, Some("env"), false, false);
    write_python_tool(&fixture.path, EXECUTABLE, FAKE_SERVER);
    fixture.open_main();
    fixture
        .work
        .until("untrusted server did not settle", |work| {
            work.read(|view, _| {
                server_is(
                    view,
                    |state| matches!(state, State::NotFound(reason) if reason == TRUST_REQUIRED),
                )
            })
        });
    assert!(metadata(&fixture.work.root).is_none());
    assert!(metadata(&fixture.path).is_none());
    assert!(
        fixture
            .work
            .read(|view, _| view.python_server_detail() == Some(TRUST_REQUIRED))
    );
    cx.quit();
}

#[gpui::test]
fn switching_the_interpreter_restarts_the_server_with_the_new_python_path(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, Some("env"), true, false);
    let other = fixture.work.root.join("venv/bin");
    fs::create_dir_all(&other).unwrap();
    let interpreter = write_python_tool(&other, "python", b"#!/bin/sh\nexit 0\n");
    write_python_tool(&other, EXECUTABLE, FAKE_SERVER);
    fixture.open_main();
    fixture.ready();
    let before = fixture.metadata();
    fixture
        .work
        .update(|view, _, cx| view.select_python_interpreter(&interpreter, cx));
    fixture.configuration(&interpreter);
    fixture.ready();
    let after = fixture.metadata();
    assert_ne!(before["pid"], after["pid"]);
    assert_stopped(&before);
    cx.quit();
}

#[gpui::test]
fn granting_trust_switches_to_the_environment_server(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, Some("env"), false, false);
    fixture.open_main();
    fixture
        .work
        .until("blocked Python session did not settle", |work| {
            work.read(|view, _| server_is(view, |state| matches!(state, State::NotFound(_))))
        });
    let support = fixture.temp.path().join("support");
    fixture
        .work
        .update(|view, _, cx| view.begin_folder_trust(support, cx));
    fixture.work.until("trust prompt did not re-open", |work| {
        work.read(|view, _| view.trust_dialog_visible())
    });
    fixture
        .work
        .update(|view, _, cx| view.answer_folder_trust(true, cx));
    fixture.ready();
    fixture.configuration(&fixture.interpreter.clone());
    assert!(
        fixture.metadata()["argv"][0]
            .as_str()
            .unwrap()
            .ends_with(".venv/bin/basedpyright-langserver")
    );
    cx.quit();
}

#[gpui::test]
fn revoking_trust_stops_the_server_and_does_not_start_a_replacement(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, Some("env"), true, false);
    write_python_tool(&fixture.path, EXECUTABLE, FAKE_SERVER);
    fixture.open_main();
    fixture.ready();
    let before = fixture.metadata();
    fixture.work.update(|view, _, cx| {
        view.begin_folder_trust(fixture.temp.path().join("new-trust-store"), cx)
    });
    fixture.work.until("trust prompt did not re-open", |work| {
        work.read(|view, _| view.trust_dialog_visible())
    });
    fixture
        .work
        .update(|view, _, cx| view.answer_folder_trust(false, cx));
    fixture
        .work
        .until("untrusted server did not settle", |work| {
            work.read(|view, _| {
                server_is(
                    view,
                    |state| matches!(state, State::NotFound(reason) if reason == TRUST_REQUIRED),
                )
            })
        });
    assert_stopped(&before);
    assert_eq!(before, fixture.metadata());
    assert!(metadata(&fixture.path).is_none());
    assert!(
        fixture
            .work
            .read(|view, _| view.active_diagnostic_codes().is_empty())
    );
    cx.quit();
}

#[gpui::test]
fn quit_and_project_switch_join_the_python_sessions(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, Some("env"), true, false);
    fixture.install_ruff();
    fixture.work.write("main.py", RUFF_MAIN);
    fixture.open_main();
    fixture.ready();
    fixture.ruff_ready();
    let record = fixture.metadata();
    let ruff = ruff_record(&fixture.work.root);
    let next = fixture.temp.path().join("next");
    fs::create_dir(&next).unwrap();
    let next = next.canonicalize().unwrap();
    let handle = fixture.work.update(|view, window, cx| {
        view.request_project_switch(next.clone(), window, cx);
        window.window_handle()
    });
    let mut app = cx.clone();
    fixture.work.until("project switch did not finish", |_| {
        app.update_window(handle, |_, window, cx| {
            window
                .root::<gpui_component::Root>()
                .flatten()
                .and_then(|root| root.read(cx).view().clone().downcast::<Foundation>().ok())
                .is_some_and(|view| view.read(cx).project_root.as_ref() == Some(&next))
        })
        .unwrap()
    });
    assert_stopped(&record);

    assert_stopped(&ruff);

    let mut quitting = PythonWorkbench::new(cx, Some("env"), true, false);
    quitting.open_main();
    quitting.ready();
    let record = quitting.metadata();
    quitting.work.update(|view, _, cx| {
        view.request_quit(cx);
        assert!(view.quit_started);
    });
    cx.quit();
    assert_stopped(&record);
}

#[gpui::test]
fn power_save_attaches_only_for_an_explicit_action(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, Some("env"), true, false);
    fixture.open_main();
    fixture.ready();
    fixture
        .work
        .update(|view, _, cx| view.set_power_save(true, cx));
    fixture.work.write("paused.py", MAIN);
    fixture.open("paused.py");
    let opened = |fixture: &PythonWorkbench| {
        fixture.traffic().iter().any(|message| {
            message["method"] == "textDocument/didOpen"
                && message["params"]["textDocument"]["uri"]
                    .as_str()
                    .is_some_and(|uri| uri.ends_with("paused.py"))
        })
    };
    assert!(!opened(&fixture));
    fixture
        .work
        .update(|view, _, cx| assert!(view.trigger_completion(cx)));
    crate::web_completion_tests::until_frame(
        &mut fixture.work,
        "explicit completion did not show",
        |work| work.read(|view, _| view.json_completion_ready("Model", false)),
    );
    assert!(opened(&fixture));
    assert!(
        fixture
            .work
            .read(|view, _| view.active_diagnostic_codes().is_empty())
    );
    cx.quit();
}

#[gpui::test]
fn the_web_status_segment_is_hidden_for_python_files(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, Some("env"), true, false);
    fixture.open_main();
    fixture.ready();
    assert!(
        fixture
            .work
            .read(|view, _| view.web_server_status_label().is_none())
    );
    fixture.work.write("style.css", "a {}");
    fixture.open("style.css");
    assert!(
        fixture
            .work
            .read(|view, _| view.web_server_status_label().unwrap().starts_with("CSS"))
    );
    assert!(
        fixture
            .work
            .read(|view, _| view.python_status_label().is_some())
    );
    cx.quit();
}

#[gpui::test]
fn real_path_diagnostics_reach_a_document_opened_through_a_symlinked_root(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, Some("env"), true, true);
    fixture.work.update(|view, window, cx| {
        let path = view.project_root.as_ref().unwrap().join("main.py");
        view.open_document(path, cx);
        view.focus_editor(window, cx);
    });
    fixture.ready();
    assert!(
        fixture
            .work
            .read(|view, _| view.project_root.as_ref().unwrap().ends_with("linked"))
    );
    assert_eq!(
        fixture.work.read(|view, _| view.active_diagnostic_codes()),
        ["reportArgumentType"]
    );
    cx.quit();
}

#[gpui::test]
fn disabling_the_python_setting_stops_the_running_session(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, Some("env"), true, false);
    fixture.open_main();
    fixture.ready();
    let record = fixture.metadata();
    fixture.work.update(|view, _, cx| {
        let settings = crate::state::settings::Settings {
            python_language_server_enabled: false,
            ..view.settings.clone()
        };
        view.apply_settings(Ok(settings), cx);
    });
    fixture
        .work
        .until("disabled Python session did not exit", |work| {
            work.read(|view, _| !view.web_language_restart_running())
                && !process_group_alive(pid(&record, "pid"))
        });
    assert_stopped(&record);
    assert_eq!(
        fixture.work.read(|view, _| view.python_server_suffix()),
        Some("disabled")
    );
    cx.quit();
}

fn ruff_record(directory: &Path) -> Value {
    serde_json::from_slice(&fs::read(directory.join("ruff-server.json")).unwrap()).unwrap()
}

#[gpui::test]
fn a_python_document_attaches_to_both_servers(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, Some("env"), true, false);
    let ruff = fixture.install_ruff();
    fixture.work.write("main.py", RUFF_MAIN);
    fixture.open_main();
    fixture.ready();
    fixture.ruff_ready();
    let record = ruff_record(&fixture.work.root);
    assert_ruff_executable(&record, &ruff);
    assert_eq!(
        record["argv"],
        serde_json::json!([record["argv"][0], "server"])
    );
    fixture.work.read(|view, _| {
        let id = view.documents.active.unwrap();
        let ruff = view.web_document_server_for(id, ServerKind::Ruff).unwrap();
        let python = view
            .web_document_server_for(id, ServerKind::Python)
            .unwrap();
        assert_ne!(ruff.3, python.3);
    });
    cx.quit();
}

#[gpui::test]
fn ruff_diagnostics_are_listed_beside_the_type_checker_s(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, Some("env"), true, true);
    fixture.install_ruff();
    fixture.work.write("main.py", RUFF_MAIN);
    fixture.open_main();
    fixture.ready();
    fixture.ruff_ready();
    fixture.work.update(|view, window, cx| {
        view.toggle_tool_window(ToolWindowId::Problems, window, cx);
    });
    fixture.work.read(|view, _| {
        let tree = view.problems_window.model.tree();
        for code in ["F401", "reportArgumentType"] {
            assert!(tree.rows().iter().any(|row| matches!(
                tree.get(&row.key),
                Some(ProblemNode::Problem(problem)) if problem.diagnostic.code.as_deref() == Some(code)
            )));
        }
    });
    cx.quit();
}

#[gpui::test]
fn a_missing_ruff_leaves_the_python_server_running_and_adds_the_hint(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, Some("env"), true, false);
    fixture.open_main();
    fixture.ready();
    fixture
        .work
        .until("Ruff missing hint did not settle", |work| {
            work.read(|view, _| view.ruff_server_hint().is_some())
        });
    fixture
        .work
        .update(|view, _, cx| view.toggle_python_interpreter_menu(Rect::default(), cx));
    let index = fixture.work.read(|view, _| {
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert!(
            rows.iter()
                .any(|row| row.title() == "Ruff is not installed in .venv")
        );
        assert!(
            rows.iter()
                .any(|row| row.title() == "Restart Python Language Servers" && row.enabled)
        );
        let copy = rows.iter().find(|row| row.title() == "Copy").unwrap();
        copy.choice.unwrap()
    });
    fixture
        .work
        .update(|view, _, cx| view.pick_python_interpreter_menu(index, cx));
    fixture.work.visual.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap(),
            ".venv/bin/python -m pip install ruff"
        );
    });
    cx.quit();
}

#[gpui::test]
fn power_save_hides_ruff_diagnostics_and_stops_sync_on_type(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, None, true, false);
    fixture.install_ruff();
    fixture.work.write("main.py", RUFF_MAIN);
    fixture.open_main();
    fixture.ruff_ready();
    fixture.work.update(|view, _, cx| {
        assert!(view.web_ready_session(ServerKind::Python).is_none());
        view.toggle_python_interpreter_menu(Rect::default(), cx);
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert!(
            rows.iter()
                .any(|row| row.title() == "Restart Python Language Servers" && row.enabled)
        );
        view.clear_menu(cx);
        view.set_power_save(true, cx);
    });
    fixture.work.keys("end space");
    assert!(
        fixture
            .work
            .read(|view, _| view.active_diagnostic_codes().is_empty())
    );
    assert!(
        !fixture
            .ruff_traffic()
            .iter()
            .any(|message| message["method"] == "textDocument/didChange")
    );
    fixture
        .work
        .update(|view, _, cx| view.set_power_save(false, cx));
    fixture.ruff_ready();
    assert!(
        fixture
            .ruff_traffic()
            .iter()
            .any(|message| message["method"] == "textDocument/didChange")
    );
    cx.quit();
}

#[gpui::test]
fn a_css_document_gets_no_ruff_session(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, None, true, false);
    fixture.install_ruff();
    fixture.work.write("index.css", "body { color: red }");
    fixture.open("index.css");
    assert!(
        fixture
            .work
            .read(|view, _| view.web_server_state(ServerKind::Ruff).is_none())
    );
    assert!(fixture.ruff_traffic().is_empty());
    cx.quit();
}

#[gpui::test]
fn trust_changes_restart_ruff_between_path_and_the_environment(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, None, false, false);
    let local = fixture.install_ruff();
    let external = write_python_tool(&fixture.path, "ruff", FAKE_SERVER);
    fixture.work.write("main.py", RUFF_MAIN);
    fixture.open_main();
    fixture.ruff_ready();
    let first = ruff_record(&fixture.path);
    assert_ruff_executable(&first, &external);
    assert!(!fixture.work.root.join("ruff-server.json").exists());

    let mut answer = |trusted, store: &str| {
        fixture.work.update(|view, _, cx| {
            view.begin_folder_trust(fixture.temp.path().join(store), cx);
        });
        fixture.work.until("trust prompt did not re-open", |work| {
            work.read(|view, _| view.trust_dialog_visible())
        });
        fixture
            .work
            .update(|view, _, cx| view.answer_folder_trust(trusted, cx));
        fixture.ruff_ready();
    };
    answer(true, "support");
    answer(false, "new-trust-store");
    let project = ruff_record(&fixture.work.root);
    assert_ruff_executable(&project, &local);
    assert_stopped(&first);
    assert_stopped(&project);
    assert_ne!(first["pid"], ruff_record(&fixture.path)["pid"]);
    cx.quit();
}

#[gpui::test]
fn changing_the_interpreter_and_ruff_setting_retires_ruff(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, Some("env"), true, false);
    fixture.install_ruff();
    let bin = fixture.work.root.join("venv/bin");
    fs::create_dir_all(&bin).unwrap();
    let next = write_python_tool(&bin, "python", b"#!/bin/sh\nexit 0\n");
    let next_ruff = write_python_tool(&bin, "ruff", FAKE_SERVER);
    write_python_tool(&bin, EXECUTABLE, FAKE_SERVER);
    fixture.work.write("main.py", RUFF_MAIN);
    fixture.open_main();
    fixture.ruff_ready();
    let previous = ruff_record(&fixture.work.root);
    fixture
        .work
        .update(|view, _, cx| view.select_python_interpreter(&next, cx));
    fixture.ruff_ready();
    let switched = ruff_record(&fixture.work.root);
    assert_stopped(&previous);
    assert_ruff_executable(&switched, &next_ruff);
    let set_ruff = |fixture: &mut PythonWorkbench, enabled| {
        fixture.work.update(|view, _, cx| {
            let settings = crate::state::settings::Settings {
                ruff_enabled: enabled,
                ..view.settings.clone()
            };
            view.apply_settings(Ok(settings), cx);
        });
    };
    set_ruff(&mut fixture, false);
    fixture.ready();
    assert_stopped(&switched);
    fixture.work.read(|view, _| {
        assert_eq!(view.active_diagnostic_codes(), ["reportArgumentType"]);
        assert!(view.web_server_state(ServerKind::Ruff).is_none());
    });
    let configuration: Value =
        serde_json::from_slice(&fs::read(fixture.work.root.join("configuration.json")).unwrap())
            .unwrap();
    assert!(
        configuration[1]
            .get("diagnosticSeverityOverrides")
            .is_none()
    );
    set_ruff(&mut fixture, true);
    fixture.ruff_ready();
    cx.quit();
}

#[gpui::test]
fn quit_joins_the_ruff_session(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, None, true, false);
    fixture.install_ruff();
    fixture.work.write("main.py", RUFF_MAIN);
    fixture.open_main();
    fixture.ruff_ready();
    let record = ruff_record(&fixture.work.root);
    fixture.work.update(|view, _, cx| view.request_quit(cx));
    cx.quit();
    assert_stopped(&record);
}

fn assert_ruff_executable(record: &Value, executable: &Path) {
    assert_eq!(
        Path::new(record["argv"][0].as_str().unwrap())
            .canonicalize()
            .unwrap(),
        executable.canonicalize().unwrap()
    );
}

#[gpui::test]
fn the_python_menu_restarts_python_and_ruff_without_restarting_css(cx: &mut TestAppContext) {
    let mut fixture = PythonWorkbench::new(cx, Some("env"), true, false);
    fixture.install_ruff();
    write_python_tool(&fixture.path, "node", b"#!/bin/sh\nexit 0\n");
    write_python_tool(
        &fixture.path,
        "vscode-css-language-server",
        include_bytes!("web_lsp/fake-web-server.py"),
    );
    fixture.work.write("style.css", "a { color: red }\n");
    fixture.open("style.css");
    fixture.ready();
    fixture.work.update(|view, _, cx| {
        assert!(view.web_ready_session(ServerKind::Css).is_some());
        view.toggle_python_interpreter_menu(Rect::default(), cx);
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert!(
            rows.iter()
                .any(|row| row.title() == "Restart Python Language Servers" && !row.enabled)
        );
        view.clear_menu(cx);
    });
    fixture.work.write("main.py", RUFF_MAIN);
    fixture.open_main();
    fixture.ready();
    fixture.ruff_ready();

    let connections = |work: &Workbench| {
        work.read(|view, _| {
            [ServerKind::Python, ServerKind::Ruff, ServerKind::Css].map(|kind| {
                view.web_ready_session(kind)
                    .map(|(_, connection, _)| connection.process_id)
            })
        })
    };
    let [python, ruff, css] = connections(&fixture.work).map(Option::unwrap);
    fixture.work.update(|view, window, cx| {
        view.toggle_python_interpreter_menu(Rect::default(), cx);
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert!(
            !rows
                .iter()
                .any(|row| row.title() == "Restart Web Language Servers")
        );
        let restart = rows
            .iter()
            .position(|row| row.title() == "Restart Python Language Servers" && row.enabled)
            .expect("the Python restart row is enabled");
        let effect = view.menu.as_mut().unwrap().state.activate(0, restart);
        view.menu_effect(effect, window, cx);
    });

    fixture
        .work
        .until("both Python sessions restarted", |work| {
            let [new_python, new_ruff, current_css] = connections(work);
            assert_eq!(current_css, Some(css));
            new_python.is_some_and(|pid| pid != python) && new_ruff.is_some_and(|pid| pid != ruff)
        });
    assert!(!process_group_alive(python as i32));
    assert!(!process_group_alive(ruff as i32));
    cx.quit();
}
