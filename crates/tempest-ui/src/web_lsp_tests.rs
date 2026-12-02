use super::*;
use crate::{
    project_switch::{build_root, install},
    state::{
        dialog::Choice,
        dock::ToolWindowId,
        lsp::tests::{Fixture, process_group_alive},
        problems_window::{ProblemNode, Tab},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{Entity, TestAppContext, VisualTestContext, WindowHandle};
use gpui_component::Root;
use serde_json::Value;
use std::{
    fs,
    os::unix::fs::symlink,
    path::Path,
    time::{Duration, Instant},
};
use tempest_text::{EditCommand, EditKind};

struct Workbench {
    fixture: Fixture,
    window: WindowHandle<Root>,
    owner: Entity<Foundation>,
}

impl Workbench {
    fn new(cx: &mut TestAppContext, trusted: bool) -> Self {
        cx.executor().allow_parking();
        let fixture = Fixture::new(false);
        let root = fixture.root.canonicalize().unwrap();
        let support = fixture.temp.path().join("support");
        if trusted {
            tempest_project::TrustStore::load(&support)
                .trust(&root)
                .unwrap();
        }
        let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/web_lsp/fake-web-server.py");
        for binary in ["vscode-css-language-server", "vscode-html-language-server"] {
            symlink(&fake, root.join("node_modules/.bin").join(binary)).unwrap();
        }
        fs::copy(&fake, root.join(crate::state::tailwind::SERVER)).unwrap();
        for (file, text) in [
            ("style.css", "a { color: red }\n"),
            ("theme.scss", "$accent: red;\n"),
            ("legacy.less", "@accent: red;\n"),
            ("index.html", "<p>hello</p>\n"),
            ("script.ts", "export const k = 1;\n"),
        ] {
            fs::write(root.join(file), text).unwrap();
        }
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
            install(support.clone(), &root, |_| {}, app);
        });
        let window = cx.add_window(|window, cx| {
            let owner = build_root(window, cx, root, None, support, Ok(Default::default()));
            owner.update(cx, |view, _| {
                view.lsp_environment = fixture.environment.clone()
            });
            Root::new(owner, window, cx)
        });
        let owner = foundation(window, cx);
        Self {
            fixture,
            window,
            owner,
        }
    }

    fn open(&self, file: &str, cx: &mut TestAppContext) -> DocumentId {
        let path = self.fixture.root.join(file);
        self.owner
            .update(cx, |view, cx| view.open_document(path, cx));
        self.owner
            .read_with(cx, |view, _| view.documents.active.unwrap())
    }

    fn ready(&self, cx: &mut TestAppContext) {
        wait(cx, |cx| {
            self.owner.read_with(cx, |view, _| view.web_lsp_settled())
        });
    }

    fn pid(&self, kind: ServerKind, cx: &TestAppContext) -> i32 {
        self.owner.read_with(cx, |view, _| {
            view.web_lsp.sessions[&kind]
                .status
                .connection
                .as_ref()
                .unwrap()
                .process_id as i32
        })
    }

    fn messages(&self, pid: i32) -> Vec<Value> {
        let path = self.fixture.root.join(format!("web-lsp-{pid}.jsonl"));
        crate::lsp_trace::complete_records(&fs::read(path).unwrap_or_default()).collect()
    }
}

fn foundation(window: WindowHandle<Root>, cx: &mut TestAppContext) -> Entity<Foundation> {
    window
        .root(cx)
        .unwrap()
        .read_with(cx, |root, _| root.view().clone().downcast().unwrap())
}

#[track_caller]
fn wait(cx: &mut TestAppContext, mut condition: impl FnMut(&mut TestAppContext) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        cx.run_until_parked();
        if condition(cx) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "web language server condition did not settle"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui::test]
fn attach_edit_and_close_route_to_the_matching_servers(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true);
    let ts = workbench.open("script.ts", cx);
    wait(cx, |cx| {
        workbench.owner.read_with(cx, |view, _| {
            view.documents.get(ts).unwrap().diagnostics.entries.len() == 1
        })
    });
    let css = workbench.open("style.css", cx);
    workbench.ready(cx);
    for file in ["theme.scss", "legacy.less", "index.html"] {
        workbench.open(file, cx);
        workbench.ready(cx);
    }
    let html = workbench
        .owner
        .read_with(cx, |view, _| view.documents.active.unwrap());
    let css_pid = workbench.pid(ServerKind::Css, cx);
    let html_pid = workbench.pid(ServerKind::Html, cx);
    assert_ne!(css_pid, html_pid);

    let mut visual = VisualTestContext::from_window(workbench.window.into(), cx);
    visual.update(|window, cx| {
        workbench.owner.update(cx, |view, cx| {
            view.toggle_tool_window(ToolWindowId::Problems, window, cx);
        });
    });
    visual.run_until_parked();
    assert!(
        visual
            .debug_bounds("problems-detail-html · fake-web-warning")
            .is_some()
    );
    workbench.owner.update(cx, |view, _| {
        view.problems_window.model.tab = Tab::Project;
        view.sync_problems_window();
    });
    workbench.owner.read_with(cx, |view, _| {
        assert_eq!(view.web_lsp.sessions.len(), 2);
        let tree = view.problems_window.model.tree();
        let mut messages: Vec<_> = tree
            .rows()
            .iter()
            .filter_map(|row| match tree.get(&row.key) {
                Some(ProblemNode::Problem(problem)) => Some(problem.diagnostic.message.as_str()),
                _ => None,
            })
            .collect();
        messages.sort_unstable();
        assert_eq!(messages.len(), 5);
        assert!(messages.contains(&"real framed diagnostic"));
        for language in ["css", "scss", "less", "html"] {
            assert!(messages.iter().any(|message| message.starts_with(language)));
        }
        let css_doc = view.documents.get(css).unwrap();
        let ts_doc = view.documents.get(ts).unwrap();
        assert_eq!(
            css_doc.diagnostics.entries[0].server,
            view.web_lsp.sessions[&ServerKind::Css]
                .status
                .server
                .unwrap()
        );
        assert_eq!(
            ts_doc.diagnostics.entries[0].server,
            view.lsp_status.server.unwrap()
        );
        assert_ne!(
            css_doc.diagnostics.entries[0].server,
            ts_doc.diagnostics.entries[0].server
        );
        assert!(ts_doc.web_edits.is_none());
        assert!(css_doc.lsp_edits.is_none());
    });

    for (id, pid, file) in [(html, html_pid, "index.html"), (css, css_pid, "style.css")] {
        visual.update(|window, cx| {
            workbench
                .owner
                .update(cx, |view, cx| view.switch_document(id, window, cx));
        });
        workbench.owner.update(cx, |view, cx| {
            for text in ["x", "y"] {
                view.edit(EditCommand::Insert(text), EditKind::Isolated, cx);
                view.sync_language_server(cx);
            }
        });
        workbench.ready(cx);
        workbench.owner.update(cx, |view, cx| {
            view.close_document(id, cx);
            view.respond_dialog(Choice::DontSave, cx);
        });
        let traffic = || {
            workbench
                .messages(pid)
                .into_iter()
                .filter(|message| {
                    message["params"]["textDocument"]["uri"]
                        .as_str()
                        .is_some_and(|uri| uri.ends_with(file))
                })
                .collect::<Vec<_>>()
        };
        wait(cx, |_| traffic().len() == 4);
        let traffic = traffic();
        assert_eq!(
            traffic
                .iter()
                .map(|message| message["method"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [
                "textDocument/didOpen",
                "textDocument/didChange",
                "textDocument/didChange",
                "textDocument/didClose"
            ]
        );
        assert_eq!(traffic[1]["params"]["contentChanges"][0]["text"], "x");
        assert_eq!(traffic[2]["params"]["contentChanges"][0]["text"], "y");
        let versions = traffic[..3]
            .iter()
            .map(|message| {
                message["params"]["textDocument"]["version"]
                    .as_i64()
                    .unwrap()
            })
            .collect::<Vec<_>>();
        assert!(versions.windows(2).all(|pair| pair[0] < pair[1]));
    }

    let opened = |messages: Vec<Value>| {
        messages
            .into_iter()
            .filter(|message| message["method"] == "textDocument/didOpen")
            .map(|message| {
                message["params"]["textDocument"]["languageId"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(opened(workbench.messages(css_pid)), ["css", "scss", "less"]);
    assert_eq!(opened(workbench.messages(html_pid)), ["html"]);
    assert_eq!(opened(workbench.fixture.messages()), ["typescript"]);
    visual.update(|window, cx| {
        workbench.owner.update(cx, |view, cx| {
            view.switch_document(ts, window, cx);
            view.edit(EditCommand::Insert(" "), EditKind::Isolated, cx);
        });
    });
    wait(cx, |_| {
        workbench.fixture.messages().iter().any(|message| {
            message["method"] == "textDocument/didChange"
                && message["params"]["textDocument"]["uri"]
                    .as_str()
                    .is_some_and(|uri| uri.ends_with("script.ts"))
        })
    });
    cx.quit();
}

#[gpui::test]
fn web_lsp_power_save_clears_rows_and_resyncs_edits_on_the_same_server(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true);
    let css = workbench.open("style.css", cx);
    workbench.ready(cx);
    let original = workbench.pid(ServerKind::Css, cx);
    workbench.owner.update(cx, |view, cx| {
        view.set_power_save(true, cx);
        let doc = view.documents.get(css).unwrap();
        assert!(doc.diagnostics.entries.is_empty());
        assert!(
            doc.held.entries.is_empty(),
            "Power Save retained web diagnostics"
        );
        view.edit(EditCommand::Insert("x"), EditKind::Isolated, cx);
        view.sync_language_server(cx);
        assert!(
            view.documents
                .get(css)
                .unwrap()
                .web_edits
                .as_ref()
                .is_some_and(|edits| !edits.is_empty()),
            "Power Save sent a passive web document change"
        );
    });
    let changed_version = workbench
        .owner
        .read_with(cx, |view, _| view.documents.get(css).unwrap().version);
    workbench.owner.update(cx, |view, cx| {
        view.set_power_save(false, cx);
    });
    workbench.ready(cx);
    workbench.owner.read_with(cx, |view, _| {
        let doc = view.documents.get(css).unwrap();
        assert!(
            !doc.diagnostics.entries.is_empty(),
            "web diagnostics did not return"
        );
        let web = &view.web_lsp.sessions[&ServerKind::Css];
        assert_eq!(web.published[doc.key().unwrap()], changed_version);
    });
    assert_eq!(workbench.pid(ServerKind::Css, cx), original);
    cx.quit();
}

#[gpui::test]
fn web_lsp_power_save_resume_revalidates_an_unedited_document(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true);
    let id = work.open("style.css", cx);
    work.ready(cx);
    let pid = work.pid(ServerKind::Css, cx);
    let (version, code) = work.owner.update(cx, |view, cx| {
        let doc = view.documents.get(id).unwrap();
        let version = doc.version;
        let code = doc.diagnostics.entries[0].code.clone();
        assert!(doc.web_edits.as_ref().unwrap().is_empty());
        view.set_power_save(true, cx);
        assert!(
            view.documents
                .get(id)
                .unwrap()
                .diagnostics
                .entries
                .is_empty()
        );
        view.set_power_save(false, cx);
        (version, code)
    });
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            let doc = view.documents.get(id).unwrap();
            view.web_lsp_settled() && doc.diagnostics.entries.iter().any(|row| row.code == code)
        })
    });
    work.owner.read_with(cx, |view, _| {
        let doc = view.documents.get(id).unwrap();
        assert_eq!(doc.version, version);
        assert_eq!(
            view.web_lsp.sessions[&ServerKind::Css].published[doc.key().unwrap()],
            version
        );
    });
    assert_eq!(work.pid(ServerKind::Css, cx), pid);
    let messages = work.messages(pid);
    let changes: Vec<_> = messages
        .iter()
        .filter(|message| message["method"] == "textDocument/didChange")
        .collect();
    assert_eq!(changes.len(), 1);
    assert_eq!(
        changes[0]["params"]["contentChanges"],
        serde_json::json!([{"text": "a { color: red }\n"}])
    );
    cx.quit();
}

#[gpui::test]
fn web_lsp_power_save_defers_new_sessions(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true);
    work.owner.update(cx, |view, cx| {
        view.set_power_save(true, cx);
        enable_tailwind(view, &work.fixture.root, cx);
    });
    for file in ["style.css", "index.html"] {
        let id = work.open(file, cx);
        wait(cx, |cx| {
            work.owner.read_with(cx, |view, _| {
                view.documents.get(id).is_some_and(|doc| doc.file.is_some())
            })
        });
    }
    work.owner.update(cx, |view, cx| {
        view.sync_language_server(cx);
        assert!(
            view.web_lsp.sessions.is_empty(),
            "web sessions started under Power Save"
        );
        view.set_power_save(false, cx);
    });
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            [ServerKind::Css, ServerKind::Html, ServerKind::Tailwind]
                .iter()
                .all(|kind| matches!(view.web_server_state(*kind), Some(State::Ready { .. })))
        })
    });
    cx.quit();
}

#[gpui::test]
fn web_lsp_power_save_sends_validation_settings_to_running_servers(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true);
    work.owner
        .update(cx, |view, cx| enable_tailwind(view, &work.fixture.root, cx));
    for file in ["style.css", "index.html"] {
        work.open(file, cx);
        work.ready(cx);
    }
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            matches!(
                view.web_server_state(ServerKind::Tailwind),
                Some(State::Ready { .. })
            )
        })
    });
    let css = work.pid(ServerKind::Css, cx);
    let html = work.pid(ServerKind::Html, cx);
    let tailwind = work.pid(ServerKind::Tailwind, cx);
    let paths: [(i32, &[&str]); 3] = [
        (css, &["/css/validate", "/scss/validate", "/less/validate"]),
        (
            html,
            &[
                "/html/validate/styles",
                "/html/validate/scripts",
                "/css/validate",
            ],
        ),
        (tailwind, &["/tailwindCSS/validate"]),
    ];
    for (enabled, request) in [(false, "validation-2"), (true, "validation-3")] {
        work.owner
            .update(cx, |view, cx| view.set_power_save(!enabled, cx));
        wait(cx, |_| {
            paths.iter().all(|(pid, keys)| {
                let messages = work.messages(*pid);
                let pushed = messages
                    .iter()
                    .rev()
                    .find(|frame| frame["method"] == "workspace/didChangeConfiguration")
                    .is_some_and(|frame| {
                        keys.iter().all(|key| {
                            frame["params"]["settings"].pointer(key) == Some(&Value::Bool(enabled))
                        })
                    });
                pushed
                    && messages.iter().any(|frame| {
                        frame["id"] == request
                            && frame["result"]
                                == Value::Array(vec![Value::Bool(enabled); keys.len()])
                    })
            })
        });
    }
    cx.quit();
}

#[gpui::test]
fn web_lsp_save_notifies_both_attached_servers(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true);
    work.owner
        .update(cx, |view, cx| enable_tailwind(view, &work.fixture.root, cx));
    let id = work.open("style.css", cx);
    work.ready(cx);
    wait(cx, |cx| {
        work.owner
            .read_with(cx, |view, _| view.tailwind_document_server(id).is_some())
    });
    let pids = [
        work.pid(ServerKind::Css, cx),
        work.pid(ServerKind::Tailwind, cx),
    ];
    work.owner.update(cx, |view, cx| {
        view.edit(EditCommand::Insert(" "), EditKind::Isolated, cx);
        view.save_document(id, cx);
    });
    wait(cx, |_| {
        pids.iter().all(|pid| {
            work.messages(*pid).iter().any(|frame| {
                frame["method"] == "textDocument/didSave"
                    && frame["params"]["textDocument"]["uri"]
                        .as_str()
                        .is_some_and(|uri| uri.ends_with("/style.css"))
            })
        })
    });
    cx.quit();
}

#[gpui::test]
fn web_lsp_attachments_and_diagnostics_survive_typescript_restart(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true);
    let css = work.open("style.css", cx);
    work.ready(cx);
    let pid = work.pid(ServerKind::Css, cx);
    work.open("script.ts", cx);
    wait(cx, |cx| {
        work.owner
            .read_with(cx, |view, _| view.language_server_ready())
    });
    work.owner.update(cx, |view, cx| {
        assert!(view.restart_language_server(cx));
        assert!(
            view.web_document_server(css).is_some()
                && !view
                    .documents
                    .get(css)
                    .unwrap()
                    .diagnostics
                    .entries
                    .is_empty(),
            "restarting TypeScript disturbed the CSS document"
        );
    });
    wait(cx, |cx| {
        work.owner
            .read_with(cx, |view, _| view.language_server_ready())
    });
    assert_eq!(work.pid(ServerKind::Css, cx), pid);
    let messages = work.messages(pid);
    assert_eq!(
        messages
            .iter()
            .filter(|frame| frame["method"] == "textDocument/didOpen")
            .count(),
        1
    );
    assert!(
        !messages
            .iter()
            .any(|frame| frame["method"] == "textDocument/didClose")
    );
    cx.quit();
}

#[gpui::test]
fn web_launch_waits_for_trust_and_reports_a_missing_server(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, false);
    fs::write(
        workbench.fixture.root.join("tailwind.config.js"),
        "module.exports = {};",
    )
    .unwrap();
    workbench.open("style.css", cx);
    wait(cx, |cx| {
        workbench.owner.read_with(cx, |view, _| {
            view.trust_dialog_visible() && view.documents_ready()
        })
    });
    workbench.owner.update(cx, |view, cx| {
        assert!(view.web_lsp.sessions.is_empty());
        // An external fake node makes discovery reach the server lookup in the untrusted case.
        let external = workbench.fixture.temp.path().join("external-bin");
        fs::create_dir(&external).unwrap();
        symlink("/usr/bin/true", external.join("node")).unwrap();
        view.lsp_environment.path = external.into_os_string();
        view.answer_folder_trust(false, cx);
    });
    wait(cx, |cx| {
        workbench.owner.read_with(cx, |view, _| {
        matches!(&view.web_lsp.sessions[&ServerKind::Css].status.state, Some(State::NotFound(reason))
            if reason.contains("npm i -g vscode-langservers-extracted"))
    })
    });
    assert!(
        !fs::read_dir(&workbench.fixture.root).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("web-lsp-")
        })
    );
    workbench.owner.read_with(cx, |view, _| {
        assert!(view.web_server_state(ServerKind::Tailwind).is_none());
    });
    cx.quit();
}

#[gpui::test]
fn a_web_crash_reopens_documents_and_a_second_crash_clears_diagnostics(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true);
    let css = workbench.open("style.css", cx);
    workbench.ready(cx);
    let old = workbench.pid(ServerKind::Css, cx);
    assert_eq!(unsafe { libc::killpg(old, libc::SIGKILL) }, 0);
    wait(cx, |cx| {
        workbench.owner.read_with(cx, |view, _| {
            view.web_lsp_settled()
                && view.web_lsp.sessions[&ServerKind::Css]
                    .status
                    .connection
                    .as_ref()
                    .unwrap()
                    .process_id as i32
                    != old
        })
    });
    let new = workbench.pid(ServerKind::Css, cx);
    assert!(!process_group_alive(old));
    assert!(
        workbench
            .messages(new)
            .iter()
            .any(|message| message["method"] == "textDocument/didOpen")
    );
    assert_eq!(unsafe { libc::killpg(new, libc::SIGKILL) }, 0);
    wait(cx, |cx| {
        workbench.owner.read_with(cx, |view, _| {
            matches!(
                view.web_lsp.sessions[&ServerKind::Css].status.state,
                Some(State::Stopped(_))
            )
        })
    });
    workbench.owner.read_with(cx, |view, _| {
        assert!(
            view.documents
                .get(css)
                .unwrap()
                .diagnostics
                .entries
                .is_empty()
        );
        assert!(!view.web_lsp_settled());
    });
    assert!(!process_group_alive(new));
    cx.quit();
}

#[gpui::test]
fn quitting_drains_all_web_server_kinds(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true);
    for file in ["style.css", "index.html"] {
        workbench.open(file, cx);
        workbench.ready(cx);
    }
    workbench.owner.update(cx, |view, cx| {
        enable_tailwind(view, &workbench.fixture.root, cx);
    });
    wait(cx, |cx| {
        workbench.owner.read_with(cx, |view, _| {
            matches!(
                view.web_server_state(ServerKind::Tailwind),
                Some(State::Ready { .. })
            )
        })
    });
    let pids = [ServerKind::Css, ServerKind::Html, ServerKind::Tailwind]
        .map(|kind| workbench.pid(kind, cx));
    workbench.owner.update(cx, |view, cx| {
        view.request_quit(cx);
        assert!(view.quit_started);
    });
    cx.quit();
    for pid in pids {
        assert!(
            !process_group_alive(pid),
            "process group {pid} survived Cmd-Q"
        );
    }
    workbench
        .owner
        .read_with(cx, |view, _| assert!(view.web_lsp.sessions.is_empty()));
}

#[gpui::test]
fn switching_projects_waits_for_web_server_exit(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true);
    for file in ["style.css", "index.html"] {
        workbench.open(file, cx);
        workbench.ready(cx);
    }
    workbench.owner.update(cx, |view, cx| {
        enable_tailwind(view, &workbench.fixture.root, cx);
    });
    wait(cx, |cx| {
        workbench.owner.read_with(cx, |view, _| {
            matches!(
                view.web_server_state(ServerKind::Tailwind),
                Some(State::Ready { .. })
            )
        })
    });
    let pids = [ServerKind::Css, ServerKind::Html, ServerKind::Tailwind]
        .map(|kind| workbench.pid(kind, cx));
    let next = workbench
        .fixture
        .root
        .canonicalize()
        .unwrap()
        .with_file_name("next");
    fs::create_dir(&next).unwrap();
    let mut visual = VisualTestContext::from_window(workbench.window.into(), cx);
    visual.update(|window, cx| {
        workbench.owner.update(cx, |view, cx| {
            view.request_project_switch(next.clone(), window, cx)
        });
    });
    wait(cx, |cx| {
        foundation(workbench.window, cx).read_with(cx, |view, _| {
            view.project_root.as_deref() == Some(next.as_path())
        })
    });
    for pid in pids {
        assert!(
            !process_group_alive(pid),
            "process group {pid} survived project switch"
        );
    }
}

#[gpui::test]
fn the_web_status_menu_restarts_and_reaps_both_servers(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true);
    for file in ["index.html", "style.css"] {
        workbench.open(file, cx);
        workbench.ready(cx);
    }
    let kinds = [ServerKind::Html, ServerKind::Css];
    let before = kinds.map(|kind| workbench.pid(kind, cx));
    let mut visual = VisualTestContext::from_window(workbench.window.into(), cx);
    visual.run_until_parked();
    let status = visual.debug_bounds("web-server-status").unwrap().center();
    crate::git_gutter_tests::click(&mut visual, status);
    visual.run_until_parked();
    workbench.owner.read_with(cx, |view, _| {
        assert!(view.web_language_server_menu_visible());
        assert_eq!(view.web_server_status_label().as_deref(), Some("CSS"));
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert_eq!(rows[0].title(), "CSS · Running");
        assert!(rows[2].enabled);
    });
    let restart = visual.debug_bounds("menu-row-0-2").unwrap().center();
    crate::git_gutter_tests::click(&mut visual, restart);
    wait(cx, |cx| {
        workbench.owner.read_with(cx, |view, _| {
            view.web_lsp_settled()
                && kinds.into_iter().zip(before).all(|(kind, old)| {
                    view.web_lsp
                        .sessions
                        .get(&kind)
                        .filter(|web| !web.published.is_empty())
                        .and_then(|web| web.status.connection.as_ref())
                        .is_some_and(|connection| connection.process_id as i32 != old)
                })
        })
    });
    for old in before {
        assert!(!process_group_alive(old));
    }
    for kind in kinds {
        assert!(
            workbench
                .messages(workbench.pid(kind, cx))
                .iter()
                .any(|message| message["method"] == "textDocument/didOpen")
        );
    }
    cx.quit();
}

#[gpui::test]
fn a_project_switch_joins_an_in_progress_web_restart(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true);
    workbench.open("style.css", cx);
    workbench.ready(cx);
    let old = workbench.pid(ServerKind::Css, cx);
    assert_eq!(unsafe { libc::killpg(old, libc::SIGSTOP) }, 0);
    let next = workbench
        .fixture
        .root
        .canonicalize()
        .unwrap()
        .with_file_name("next");
    fs::create_dir(&next).unwrap();
    let mut visual = VisualTestContext::from_window(workbench.window.into(), cx);
    visual.update(|window, cx| {
        workbench.owner.update(cx, |view, cx| {
            view.restart_web_language_servers(cx);
            assert!(view.web_language_restart_running());
            view.request_project_switch(next.clone(), window, cx);
            assert!(view.documents.tabs.is_empty());
            view.sync_project_switch(window, cx);
            assert!(view.pending_project.is_some());
        });
    });
    wait(cx, |cx| {
        foundation(workbench.window, cx).read_with(cx, |view, _| {
            view.project_root.as_deref() == Some(next.as_path())
        })
    });
    assert!(!process_group_alive(old));
}

fn enable_tailwind(view: &mut Foundation, root: &Path, cx: &mut Context<Foundation>) {
    let path = "tailwind.config.js";
    fs::write(root.join(path), "module.exports = {};").unwrap();
    view.tailwind_inputs_changed(
        &[tempest_project::ProjectChange {
            path: path.into(),
            kind: tempest_project::ChangeKind::Changed,
        }],
        cx,
    );
}
