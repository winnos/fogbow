use crate::{
    foundation::Foundation,
    project_switch::{build_root, install},
    state::{
        completion::ResolveState,
        dock::ToolWindowId,
        documents::DocumentId,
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
    os::unix::fs::{PermissionsExt, symlink},
    time::{Duration, Instant},
};
use tempest_lsp::{lifecycle::State, sync::path_to_uri, web::ServerKind};

struct Workbench {
    fixture: Fixture,
    window: WindowHandle<Root>,
    owner: Entity<Foundation>,
}

impl Workbench {
    fn new(cx: &mut TestAppContext, trusted: bool, linked: bool) -> Self {
        cx.executor().allow_parking();
        let fixture = Fixture::new(false);
        let root = fixture.root.canonicalize().unwrap();
        let bin = fixture.temp.path().join("rust-bin");
        fs::create_dir(&bin).unwrap();
        let fake = bin.join("rust-analyzer");
        fs::write(&fake, include_bytes!("rust_lsp/fake-rust-analyzer.py")).unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        fs::create_dir(root.join("src")).unwrap();
        fs::write(root.join("src/lib.rs"), "fn example() { let _ = Has; }\n").unwrap();
        fs::write(root.join("src/other.rs"), "fn other() {}\n").unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"example\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        fs::write(root.join("script.ts"), "export const k = 1;\n").unwrap();
        let support = fixture.temp.path().join("support");
        if trusted {
            tempest_project::TrustStore::load(&support)
                .trust(&root)
                .unwrap();
        }
        let opened = if linked {
            let link = fixture.temp.path().join("linked-project");
            symlink(&root, &link).unwrap();
            link
        } else {
            root
        };
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
            install(support.clone(), &opened, |_| {}, app);
        });
        let window = cx.add_window(|window, cx| {
            let owner = build_root(window, cx, opened, None, support, Ok(Default::default()));
            owner.update(cx, |view, _| {
                view.settings.eslint_enabled = false;
                view.settings.project_errors = false;
                view.lsp_environment = fixture.environment.clone();
                // Rust tooling uses Run's PATH instead of the TypeScript server's PATH.
                view.run_environment = Some(bin.into_os_string());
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

    fn open(&self, path: &str, cx: &mut TestAppContext) -> DocumentId {
        self.owner.update(cx, |view, cx| {
            let path = view.project_root.as_ref().unwrap().join(path);
            view.open_document(path, cx);
        });
        self.owner
            .read_with(cx, |view, _| view.documents.active.unwrap())
    }

    fn ready(&self, cx: &mut TestAppContext) {
        wait(cx, |cx| {
            self.owner.read_with(cx, |view, _| view.web_lsp_settled())
        });
    }

    fn messages(&self, method: &str) -> Vec<Value> {
        let log = fs::read(self.fixture.root.join("rust-analyzer.jsonl")).unwrap_or_default();
        crate::lsp_trace::complete_records(&log)
            .filter(|message| message["method"] == method)
            .collect()
    }

    fn process_ids(&self, cx: &mut TestAppContext) -> (i32, i32, i32) {
        let root = &self.fixture.root;
        let group = || {
            let text = fs::read_to_string(root.join("rust-cargo-pids")).ok()?;
            let (leader, child) = text.trim().split_once(' ')?;
            Some((leader.parse::<i32>().ok()?, child.parse::<i32>().ok()?))
        };
        wait(cx, |_| group().is_some());
        let (cargo, descendant) = group().unwrap();
        let server = fs::read_to_string(root.join("rust-analyzer-started"))
            .unwrap()
            .parse::<i32>()
            .unwrap();
        assert_eq!(unsafe { libc::getpgid(server) }, server);
        assert_eq!(unsafe { libc::getpgid(cargo) }, cargo);
        assert_eq!(unsafe { libc::getpgid(descendant) }, cargo);
        assert_ne!(server, cargo);
        (server, cargo, descendant)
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
            "Rust server condition did not settle"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn assert_reaped((server, cargo, descendant): (i32, i32, i32)) {
    assert!(
        !process_group_alive(server),
        "Rust server {server} survived"
    );
    assert!(!process_group_alive(cargo), "Cargo group {cargo} survived");
    assert_eq!(unsafe { libc::kill(descendant, 0) }, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
}

#[gpui::test]
fn rust_lsp_completion_hover_diagnostics_and_save_in_a_mixed_project(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, true);
    let ts = work.open("script.ts", cx);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            !view
                .documents
                .get(ts)
                .unwrap()
                .diagnostics
                .entries
                .is_empty()
        })
    });
    work.open("src/other.rs", cx);
    work.ready(cx);
    let rust = work.open("src/lib.rs", cx);
    work.ready(cx);
    let root = work.fixture.root.canonicalize().unwrap();
    let uri = path_to_uri(&root.join("src/lib.rs")).unwrap();
    let initialize = work.messages("initialize");
    assert_eq!(initialize.len(), 1, "Rust files share one project session");
    assert_eq!(
        initialize[0]["params"]["rootUri"],
        path_to_uri(&root).unwrap()
    );
    let opens = work.messages("textDocument/didOpen");
    assert_eq!(opens.len(), 2);
    assert_eq!(opens[1]["params"]["textDocument"]["languageId"], "rust");
    assert_eq!(opens[1]["params"]["textDocument"]["uri"], uri);
    assert_eq!(
        initialize[0]["params"]["capabilities"]["textDocument"]["completion"]["completionItem"]["resolveSupport"]
            ["properties"][2],
        "additionalTextEdits"
    );
    assert!(initialize[0]["params"]["capabilities"]["textDocument"]["diagnostic"].is_null());
    assert_eq!(
        work.fixture
            .messages()
            .iter()
            .filter(|message| message["method"] == "textDocument/didOpen")
            .count(),
        1
    );
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    visual.update(|window, cx| {
        window.activate_window();
        work.owner.update(cx, |view, cx| {
            view.toggle_tool_window(ToolWindowId::Problems, window, cx);
            view.focus_editor(window, cx);
        });
    });
    work.owner.update(cx, |view, cx| {
        let rust_server = view.web_document_server(rust).unwrap().3;
        let rust_doc = view.documents.get(rust).unwrap();
        assert_eq!(rust_doc.diagnostics.entries[0].server, rust_server);
        assert_ne!(view.documents.get(ts).unwrap().diagnostics.entries[0].server, rust_server);
        view.problems_window.model.tab = Tab::Project;
        view.sync_problems_window();
        let tree = view.problems_window.model.tree();
        assert!(tree.rows().iter().any(|row| {
            matches!(tree.get(&row.key), Some(ProblemNode::File { label, .. }) if label == "src/lib.rs")
        }));
        view.select_at("fn example() { let _ = Has".len(), false, false, cx);
    });
    // Let the editor adopt the active Rust document and its focus before requesting completion.
    visual.update(|window, cx| window.simulate_next_frame(cx));
    visual.run_until_parked();
    work.owner
        .update(cx, |view, cx| assert!(view.trigger_completion(cx)));
    let completion_deadline = Instant::now() + Duration::from_secs(7);
    wait(cx, |_| {
        visual.update(|window, cx| window.simulate_next_frame(cx));
        work.owner.read_with(&visual, |view, _| {
            let resolved = view.documents.get(rust).unwrap().completion.showing.as_ref()
                .and_then(|list| {
                    let row = list.view.get(list.selected)?;
                    assert_eq!(list.payload[row.item as usize].label, "HashMap");
                    list.resolve.get(&row.item)
                })
                .is_some_and(|state| matches!(state, ResolveState::Resolved(answer)
                    if answer.documentation.as_ref().is_some_and(|doc| doc.text == "**Rust completion**")));
            assert!(resolved || Instant::now() < completion_deadline,
                "Rust completion did not resolve: {}; completion requests: {:?}; resolve requests: {:?}",
                view.arrange_completion_scene_evidence(),
                work.messages("textDocument/completion"),
                work.messages("completionItem/resolve"));
            resolved
        })
    });
    visual.update(|window, cx| {
        work.owner.update(cx, |view, cx| {
            assert!(view.accept_completion(window, cx));
            view.save_document(rust, cx);
        });
    });
    wait(cx, |_| !work.messages("textDocument/didSave").is_empty());
    assert_eq!(work.messages("completionItem/resolve").len(), 1);
    assert_eq!(
        work.messages("textDocument/didSave")[0]["params"]["textDocument"]["uri"],
        uri
    );
    assert_eq!(
        fs::read_to_string(root.join("src/lib.rs")).unwrap(),
        "use std::collections::HashMap;\nfn example() { let _ = HashMap; }\n"
    );
    work.owner.update(cx, |view, cx| {
        view.select_at(3, false, false, cx);
        assert!(view.show_hover(cx));
    });
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.hover_documentation
                .documentation
                .as_ref()
                .is_some_and(|answer| format!("{:?}", answer.model.blocks).contains("Rust hover"))
        })
    });
    work.owner
        .update(cx, |view, cx| view.close_document(rust, cx));
    wait(cx, |_| !work.messages("textDocument/didClose").is_empty());
    assert_eq!(
        work.messages("textDocument/didClose")[0]["params"]["textDocument"]["uri"],
        uri
    );
    work.owner.read_with(cx, |view, _| {
        let tree = view.problems_window.model.tree();
        assert!(!tree.rows().iter().any(|row| {
            matches!(tree.get(&row.key), Some(ProblemNode::File { label, .. }) if label == "src/lib.rs")
        }));
    });
    cx.quit();
}

#[gpui::test]
fn rust_lsp_untrusted_project_does_not_launch(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, false, false);
    wait(cx, |cx| {
        work.owner
            .read_with(cx, |view, _| view.trust_dialog_visible())
    });
    work.owner
        .update(cx, |view, cx| view.answer_folder_trust(false, cx));
    work.open("src/lib.rs", cx);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            matches!(view.web_server_state(ServerKind::Rust), Some(State::NotFound(reason))
                if crate::framework_lsp::needs_trust(ServerKind::Rust, reason))
        })
    });
    assert!(!work.fixture.root.join("rust-analyzer-started").exists());
    cx.quit();
}

fn quit(cx: &mut TestAppContext, forced: bool) {
    let work = Workbench::new(cx, true, false);
    if forced {
        fs::write(work.fixture.root.join("stall-rust-shutdown"), "").unwrap();
    }
    work.open("src/lib.rs", cx);
    work.ready(cx);
    let pids = work.process_ids(cx);
    work.owner.update(cx, |view, cx| {
        view.request_quit(cx);
        assert!(view.quit_started);
    });
    cx.quit();
    assert_reaped(pids);
    assert_eq!(work.messages("shutdown").len(), 1);
    assert_eq!(work.messages("exit").len(), usize::from(!forced));
}

#[gpui::test]
fn rust_lsp_cmd_q_reaps_graceful_shutdown(cx: &mut TestAppContext) {
    quit(cx, false);
}

#[gpui::test]
fn rust_lsp_cmd_q_reaps_forced_shutdown(cx: &mut TestAppContext) {
    quit(cx, true);
}

#[gpui::test]
fn rust_lsp_project_switch_waits_for_forced_cleanup(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, false);
    fs::write(work.fixture.root.join("stall-rust-shutdown"), "").unwrap();
    work.open("src/lib.rs", cx);
    work.ready(cx);
    let pids = work.process_ids(cx);
    let next = work
        .fixture
        .root
        .canonicalize()
        .unwrap()
        .with_file_name("next");
    fs::create_dir(&next).unwrap();
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    visual.update(|window, cx| {
        work.owner.update(cx, |view, cx| {
            view.request_project_switch(next.clone(), window, cx);
            view.sync_project_switch(window, cx);
        });
    });
    wait(cx, |cx| {
        foundation(work.window, cx).read_with(cx, |view, _| {
            view.project_root.as_deref() == Some(next.as_path())
        })
    });
    assert_reaped(pids);
    assert_eq!(work.messages("shutdown").len(), 1);
    assert!(work.messages("exit").is_empty());
    cx.quit();
}
