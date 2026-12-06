use crate::{
    foundation::Foundation,
    intentions::PreviewState,
    project_switch::{build_root, install},
    state::{
        actions::ActionId,
        completion::ResolveState,
        dock::ToolWindowId,
        documents::DocumentId,
        find_results::Status,
        lsp::tests::{Fixture, process_group_alive},
        problems_window::{ProblemNode, Tab},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{Entity, EntityInputHandler, TestAppContext, VisualTestContext, WindowHandle};
use gpui_component::Root;
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    time::{Duration, Instant},
};
use tempest_lsp::{lifecycle::State, sync::path_to_uri, web::ServerKind};

const RUST_RENAME_SOURCE: &str = "fn old() { old(); }\n";
const RUST_RENAME_CALLER: &str = "fn other() { crate::old(); }\n";
const RUST_RENAME: &str = "textDocument/rename";
const INLAY_HINT: &str = "textDocument/inlayHint";
const CONFIGURE: &str = "workspace/didChangeConfiguration";
const CODE_ACTION: &str = "textDocument/codeAction";
const RESOLVE_ACTION: &str = "codeAction/resolve";
const RUST_ACTION_RESULT: &str = "fn old() { new(); }\n";

struct Workbench {
    fixture: Fixture,
    window: WindowHandle<Root>,
    owner: Entity<Foundation>,
}

impl Workbench {
    fn new(cx: &mut TestAppContext, trusted: bool, linked: bool) -> Self {
        Self::with_settings(cx, trusted, linked, |_, _| {})
    }

    fn with_settings(
        cx: &mut TestAppContext,
        trusted: bool,
        linked: bool,
        arrange: impl FnOnce(&Path, &Path),
    ) -> Self {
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
        arrange(&root, &support);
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
            let settings = crate::foundation::read_settings(&support);
            let owner = build_root(window, cx, opened, None, support, settings);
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

    #[track_caller]
    fn wait_for_inlay_hints(&self, cx: &mut TestAppContext) {
        // The inlay request runs in a separate task, so didClose can overtake it.
        wait(cx, |cx| {
            !self.messages(INLAY_HINT).is_empty()
                && self
                    .owner
                    .read_with(cx, |view, _| view.inlay_hints_settled())
        });
    }

    fn messages(&self, method: &str) -> Vec<Value> {
        self.server_log()
            .into_iter()
            .filter(|message| message["method"] == method)
            .collect()
    }

    fn server_log(&self) -> Vec<Value> {
        let log = fs::read(self.fixture.root.join("rust-analyzer.jsonl")).unwrap_or_default();
        crate::lsp_trace::complete_records(&log).collect()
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

#[gpui::test]
fn rust_lsp_status_menu_restarts_the_running_server(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, false);
    work.open("src/lib.rs", cx);
    work.ready(cx);
    let process_id = |cx: &TestAppContext| {
        work.owner.read_with(cx, |view, _| {
            view.web_ready_session(ServerKind::Rust)
                .map(|(_, connection, _)| connection.process_id)
        })
    };
    let old = process_id(cx).expect("rust-analyzer is running");
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    wait(cx, |_| visual.debug_bounds("web-server-status").is_some());
    let status = visual.debug_bounds("web-server-status").unwrap().center();
    crate::git_gutter_tests::click(&mut visual, status);
    visual.update(|window, cx| {
        work.owner.update(cx, |view, cx| {
            let menu = &mut view.menu.as_mut().unwrap().state;
            let restart = menu.levels[0]
                .rows
                .iter()
                .position(|row| row.title() == "Restart Rust Language Server" && row.enabled)
                .expect("the Rust restart row is enabled");
            let effect = menu.activate(0, restart);
            view.menu_effect(effect, window, cx);
        });
    });
    wait(cx, |cx| process_id(cx).is_some_and(|new| new != old));
    assert!(!process_group_alive(old as i32));
    cx.quit();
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

fn location(path: &Path, start: u32, end: u32) -> Value {
    json!({
        "uri": path_to_uri(path).unwrap(),
        "range": {
            "start": {"line": 0, "character": start},
            "end": {"line": 0, "character": end},
        }
    })
}

fn configure_typescript(work: &Workbench, capabilities: Value, method: &str, result: Value) {
    let server = &work.fixture.server;
    let source = fs::read_to_string(server)
        .unwrap()
        .replace(
            "result=dict(capabilities={})",
            &format!(
                "result=dict(capabilities=json.loads({:?}))",
                capabilities.to_string()
            ),
        )
        .replace(
            "    if method == 'shutdown':",
            &format!(
                "    if method == {method:?}: send(dict(id=message['id'], result=json.loads({:?})))\n    if method == 'shutdown':",
                result.to_string()
            ),
        );
    fs::write(server, source).unwrap();
}

impl Workbench {
    fn focus_editor(&self, cx: &mut TestAppContext) {
        VisualTestContext::from_window(self.window.into(), cx).update(|window, cx| {
            window.activate_window();
            self.owner
                .update(cx, |view, cx| view.focus_editor(window, cx));
            window.simulate_next_frame(cx);
        });
        cx.run_until_parked();
    }

    fn select(&self, byte: usize, cx: &mut TestAppContext) {
        self.owner
            .update(cx, |view, cx| view.select_at(byte, false, false, cx));
    }

    fn caret_is(&self, name: &str, byte: usize, cx: &mut TestAppContext) -> bool {
        self.owner.read_with(cx, |view, _| {
            view.documents
                .active()
                .is_some_and(|doc| doc.name() == name && doc.selections.selections[0].head == byte)
        })
    }

    fn definitions(&self, result: Value) {
        fs::write(
            self.fixture.root.join("rust-definitions.json"),
            result.to_string(),
        )
        .unwrap();
    }
}

#[gpui::test]
fn rust_lsp_definition_navigates_in_rust_and_typescript_and_works_in_power_save(
    cx: &mut TestAppContext,
) {
    let work = Workbench::new(cx, true, false);
    let root = work.fixture.root.canonicalize().unwrap();
    configure_typescript(
        &work,
        json!({"definitionProvider": true}),
        "textDocument/definition",
        location(&root.join("script.ts"), 13, 14),
    );
    work.open("script.ts", cx);
    wait(cx, |cx| {
        work.owner
            .read_with(cx, |view, _| view.language_server_documents_synced())
    });
    work.open("src/lib.rs", cx);
    work.ready(cx);
    work.focus_editor(cx);
    work.select(23, cx);
    work.definitions(location(&root.join("src/lib.rs"), 3, 10));
    work.owner.update(cx, |view, cx| {
        assert!(
            ActionId::GoToDefinition
                .spec()
                .enabled(&view.action_context(), true)
        );
        assert!(view.go_to_definition(cx));
    });
    wait(cx, |cx| work.caret_is("lib.rs", 3, cx));
    assert_eq!(work.messages("textDocument/definition").len(), 1);
    assert!(
        !work
            .fixture
            .messages()
            .iter()
            .any(|frame| frame["method"] == "textDocument/definition")
    );

    work.owner
        .update(cx, |view, cx| view.set_power_save(true, cx));
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    visual.update(|window, cx| {
        work.owner.update(cx, |view, cx| {
            view.replace_text_in_range(Some(0..0), " ", window, cx);
        });
    });
    work.select(24, cx);
    work.definitions(location(&root.join("src/other.rs"), 3, 8));
    work.owner
        .update(cx, |view, cx| assert!(view.go_to_definition(cx)));
    wait(cx, |cx| work.caret_is("other.rs", 3, cx));
    let definitions = work.messages("textDocument/definition");
    assert_eq!(definitions.len(), 2);
    assert_eq!(definitions[1]["params"]["position"]["character"], 24);
    assert!(!work.messages("textDocument/didChange").is_empty());

    work.open("script.ts", cx);
    work.select(0, cx);
    work.owner
        .update(cx, |view, cx| assert!(view.go_to_definition(cx)));
    wait(cx, |cx| work.caret_is("script.ts", 13, cx));
    assert_eq!(work.messages("textDocument/definition").len(), 2);
    assert_eq!(
        work.fixture
            .messages()
            .iter()
            .filter(|frame| frame["method"] == "textDocument/definition")
            .count(),
        1
    );
    cx.quit();
}

#[gpui::test]
fn rust_lsp_power_save_starts_on_the_first_definition_request(cx: &mut TestAppContext) {
    let work = Workbench::with_settings(cx, true, false, |root, _| {
        fs::write(root.join("rust-publish-during-power-save"), "").unwrap();
    });
    work.owner
        .update(cx, |view, cx| view.set_power_save(true, cx));
    let id = work.open("src/lib.rs", cx);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| view.documents_ready())
    });
    work.focus_editor(cx);
    work.owner
        .update(cx, |view, cx| view.language_server_saved(id, cx));
    cx.run_until_parked();
    work.owner.read_with(cx, |view, _| {
        assert!(view.web_server_state(ServerKind::Rust).is_none());
    });
    assert!(work.messages("initialize").is_empty());

    work.select(23, cx);
    let root = work.fixture.root.canonicalize().unwrap();
    work.definitions(location(&root.join("src/other.rs"), 3, 8));
    work.owner.update(cx, |view, cx| {
        assert!(
            view.go_to_definition(cx),
            "the first definition request did not start Rust"
        );
    });
    wait(cx, |cx| work.caret_is("other.rs", 3, cx));
    let initialize = work.messages("initialize");
    assert_eq!(initialize.len(), 1);
    let options = &initialize[0]["params"]["initializationOptions"];
    assert_eq!(options["diagnostics"]["enable"], false);
    assert_eq!(options["checkOnSave"], false);
    wait(cx, |_| {
        work.server_log().iter().any(|message| {
            message["id"] == "rust-paused-diagnostic-barrier"
                && message["result"] == json!([options])
        })
    });
    work.owner.read_with(cx, |view, _| {
        for doc in &view.documents.tabs {
            assert!(doc.diagnostics.entries.is_empty());
            assert!(doc.held.entries.is_empty());
        }
    });
    assert_eq!(work.messages("textDocument/definition").len(), 1);
    cx.quit();
}

fn first_power_save_action(cx: &mut TestAppContext, action: ActionId, method: &str) {
    let work = Workbench::new(cx, true, false);
    work.owner
        .update(cx, |view, cx| view.set_power_save(true, cx));
    work.open("src/lib.rs", cx);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| view.documents_ready())
    });
    work.focus_editor(cx);
    work.select(23, cx);
    work.owner.read_with(cx, |view, _| {
        assert!(view.web_server_state(ServerKind::Rust).is_none());
        assert!(
            action.spec().enabled(&view.action_context(), true),
            "{action:?} was disabled before Rust started"
        );
    });
    VisualTestContext::from_window(work.window.into(), cx)
        .update(|window, cx| window.dispatch_action(crate::actions::action(action), cx));
    wait(cx, |_| !work.messages(method).is_empty());
    let initialize = work.messages("initialize");
    assert_eq!(initialize.len(), 1);
    let options = &initialize[0]["params"]["initializationOptions"];
    assert_eq!(options["diagnostics"]["enable"], false);
    assert_eq!(options["checkOnSave"], false);
    wait(cx, |_| {
        work.server_log().iter().any(|message| {
            message["id"]
                .as_str()
                .is_some_and(|id| id.starts_with("rust-config-"))
                && message["result"] == json!([options])
        })
    });
    cx.quit();
}

macro_rules! first_power_save_actions {
    ($($test:ident: $action:ident => $method:literal),+ $(,)?) => {
        $(
            #[gpui::test]
            fn $test(cx: &mut TestAppContext) {
                first_power_save_action(cx, ActionId::$action, $method);
            }
        )+
    };
}

first_power_save_actions! {
    rust_lsp_power_save_first_completion: TriggerCompletion => "textDocument/completion",
    rust_lsp_power_save_first_hover: ShowHover => "textDocument/hover",
    rust_lsp_power_save_first_definition: GoToDefinition => "textDocument/definition",
    rust_lsp_power_save_first_usages: FindUsages => "textDocument/references",
    rust_lsp_power_save_first_rename: RenameSymbol => "textDocument/prepareRename",
    rust_lsp_power_save_first_code_action: ShowContextActions => "textDocument/codeAction",
    rust_lsp_power_save_first_reformat: ReformatCode => "textDocument/formatting",
}

#[gpui::test]
fn rust_lsp_definition_opens_a_chooser_with_relative_paths(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, true);
    let root = work.fixture.root.canonicalize().unwrap();
    work.open("src/lib.rs", cx);
    work.ready(cx);
    work.select(23, cx);
    work.focus_editor(cx);
    work.definitions(json!([
        location(&root.join("src/lib.rs"), 3, 10),
        location(&root.join("src/other.rs"), 3, 8),
    ]));
    work.owner
        .update(cx, |view, cx| assert!(view.go_to_definition(cx)));
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.popup
                .as_ref()
                .and_then(|popup| popup.symbols.as_ref())
                .is_some_and(|symbols| {
                    symbols
                        .rows
                        .iter()
                        .map(|row| row.name.as_str())
                        .eq(["src/lib.rs:1", "src/other.rs:1"])
                })
        })
    });
    cx.quit();
}

#[gpui::test]
fn rust_lsp_definition_drops_a_reply_after_an_edit(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, false);
    let root = work.fixture.root.canonicalize().unwrap();
    work.open("src/lib.rs", cx);
    work.ready(cx);
    work.select(23, cx);
    work.focus_editor(cx);
    work.definitions(location(&root.join("src/other.rs"), 3, 8));
    let pause = root.join("pause-rust-definition");
    fs::write(&pause, "").unwrap();
    let version = work.owner.update(cx, |view, cx| {
        assert!(view.go_to_definition(cx));
        view.documents.active().unwrap().version
    });
    wait(cx, |_| !work.messages("textDocument/definition").is_empty());
    VisualTestContext::from_window(work.window.into(), cx).update(|window, cx| {
        work.owner.update(cx, |view, cx| {
            view.replace_text_in_range(Some(0..0), " ", window, cx);
            assert!(view.documents.active().unwrap().version > version);
        });
    });
    fs::remove_file(pause).unwrap();
    wait(cx, |cx| {
        work.owner
            .read_with(cx, |view, _| !view.definition_pending())
    });
    work.owner.read_with(cx, |view, _| {
        assert_eq!(view.documents.active().unwrap().name(), "lib.rs");
        assert!(
            !view
                .documents
                .tabs
                .iter()
                .any(|doc| doc.name() == "other.rs")
        );
    });
    cx.quit();
}

const REFERENCES: &str = "textDocument/references";

impl Workbench {
    fn find_usages(&self, cx: &mut TestAppContext) {
        VisualTestContext::from_window(self.window.into(), cx).update(|window, cx| {
            self.owner
                .update(cx, |view, cx| view.find_usages(window, cx));
        });
    }

    fn wait_for_usages(&self, cx: &mut TestAppContext) {
        wait(cx, |cx| {
            cx.executor().advance_clock(Duration::from_millis(25));
            self.owner.read_with(cx, |view, _| {
                view.find_window.window.active().is_some_and(|session| {
                    matches!(session.run.status, Status::Done(_) | Status::Failed(_))
                })
            })
        });
    }

    fn assert_usage_actions(&self, references: bool, code_actions: bool, cx: &mut TestAppContext) {
        self.owner.read_with(cx, |view, _| {
            let context = view.action_context();
            assert!(context.server_ready);
            assert_eq!(
                ActionId::FindUsages.spec().enabled(&context, true),
                references
            );
            assert_eq!(
                ActionId::ShowContextActions.spec().enabled(&context, true),
                code_actions
            );
        });
    }
}

#[gpui::test]
fn rust_lsp_find_usages_groups_relative_paths_under_a_symlink(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, true);
    let lib = "fn example() { let _ = Has; let _ = Has; }\n";
    let other = "fn other() { let _ = Has; }\n";
    let root = &work.fixture.root;
    fs::write(root.join("src/lib.rs"), lib).unwrap();
    fs::write(root.join("src/other.rs"), other).unwrap();
    let link = work.fixture.temp.path().join("linked-project");
    let targets: Vec<_> = [("src/lib.rs", lib), ("src/other.rs", other)]
        .into_iter()
        .flat_map(|(file, source)| {
            let path = link.join(file);
            source
                .match_indices("Has")
                .map(move |(byte, _)| location(&path, byte as u32, byte as u32 + 3))
        })
        .collect();
    fs::write(
        root.join("rust-references.json"),
        json!(targets).to_string(),
    )
    .unwrap();
    work.open("src/lib.rs", cx);
    work.ready(cx);
    work.focus_editor(cx);
    work.select(23, cx);
    work.assert_usage_actions(true, true, cx);
    work.find_usages(cx);
    work.wait_for_usages(cx);
    work.owner.read_with(cx, |view, _| {
        assert_eq!(view.project_root.as_deref(), Some(link.as_path()));
        let session = view.find_window.window.active().unwrap();
        assert!(matches!(&session.run.status, Status::Done(summary) if summary.matches == 3));
        let rows: Vec<_> = session
            .tree
            .files()
            .map(|file| {
                assert!(
                    file.occurrences
                        .iter()
                        .all(|occurrence| occurrence.kind.is_none())
                );
                (file.label.as_ref(), file.occurrences.len())
            })
            .collect();
        assert_eq!(rows, [("src/lib.rs", 2), ("src/other.rs", 1)]);
    });
    assert_eq!(work.messages(REFERENCES).len(), 1);
    assert!(work.fixture.messages().is_empty());
    cx.quit();
}

#[gpui::test]
fn rust_lsp_find_usages_uses_each_servers_capabilities_and_rejects_a_restart(
    cx: &mut TestAppContext,
) {
    let work = Workbench::new(cx, true, false);
    let root = work.fixture.root.canonicalize().unwrap();
    configure_typescript(
        &work,
        json!({"referencesProvider": true, "codeActionProvider": true}),
        REFERENCES,
        json!([location(&root.join("script.ts"), 13, 14)]),
    );
    work.open("script.ts", cx);
    wait(cx, |cx| {
        work.owner
            .read_with(cx, |view, _| view.language_server_documents_synced())
    });
    let capabilities = root.join("rust-action-capabilities.json");
    fs::write(&capabilities, r#"{"referencesProvider":true}"#).unwrap();
    let rust = work.open("src/lib.rs", cx);
    work.ready(cx);
    work.focus_editor(cx);
    work.select(23, cx);
    work.assert_usage_actions(true, false, cx);

    let origin = |cx: &mut TestAppContext| {
        work.owner.read_with(cx, |view, _| {
            view.language_action_target(rust).unwrap().origin.unwrap()
        })
    };
    let before = origin(cx);
    fs::write(root.join("rust-references.json"), "[]").unwrap();
    let pause = root.join("pause-rust-references");
    fs::write(&pause, "").unwrap();
    work.find_usages(cx);
    wait(cx, |_| work.messages(REFERENCES).len() == 1);
    fs::write(&capabilities, r#"{"codeActionProvider":true}"#).unwrap();
    work.owner
        .update(cx, |view, cx| view.restart_web_language_servers(cx));
    fs::remove_file(pause).unwrap();
    work.ready(cx);
    let after = origin(cx);
    assert_ne!(before.0, after.0);
    assert_eq!(before.1, after.1);
    work.wait_for_usages(cx);
    work.owner.read_with(cx, |view, _| {
        let session = view.find_window.window.active().unwrap();
        assert!(matches!(&session.run.status, Status::Failed(error) if error.starts_with("The file changed")));
    });

    work.focus_editor(cx);
    work.assert_usage_actions(false, true, cx);
    work.owner.update(cx, |view, cx| view.start_find_usages(cx));
    work.wait_for_usages(cx);
    work.owner.read_with(cx, |view, _| {
        let session = view.find_window.window.active().unwrap();
        assert!(matches!(&session.run.status, Status::Failed(error) if error == crate::find_usages::UNSUPPORTED));
    });

    work.open("script.ts", cx);
    work.focus_editor(cx);
    work.select(13, cx);
    work.assert_usage_actions(true, true, cx);
    work.find_usages(cx);
    work.wait_for_usages(cx);
    work.owner.read_with(cx, |view, _| {
        let session = view.find_window.window.active().unwrap();
        assert!(matches!(&session.run.status, Status::Done(summary) if summary.matches == 1));
        assert_eq!(
            session.tree.files().next().unwrap().label.as_ref(),
            "script.ts"
        );
    });
    assert_eq!(work.messages(REFERENCES).len(), 1);
    assert_eq!(
        work.fixture
            .messages()
            .iter()
            .filter(|frame| frame["method"] == REFERENCES)
            .count(),
        1
    );
    cx.quit();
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
fn rust_lsp_untrusted_project_disables_rename_and_does_not_launch(cx: &mut TestAppContext) {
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
    work.owner.read_with(cx, |view, _| {
        assert!(!view.action_context().can_rename_symbol);
    });
    assert!(!work.fixture.root.join("rust-analyzer-started").exists());
    cx.quit();
}

impl Workbench {
    fn rename_ready(&self, cx: &mut TestAppContext) -> DocumentId {
        cx.update(|app| app.bind_keys(crate::actions::key_bindings(app)));
        fs::write(self.fixture.root.join("src/lib.rs"), RUST_RENAME_SOURCE).unwrap();
        let id = self.open("src/lib.rs", cx);
        self.ready(cx);
        self.focus_editor(cx);
        self.select(4, cx);
        self.owner.read_with(cx, |view, _| {
            assert!(
                ActionId::RenameSymbol
                    .spec()
                    .enabled(&view.action_context(), true)
            );
        });
        id
    }

    fn start_rename(&self, id: DocumentId, cx: &mut TestAppContext) -> VisualTestContext {
        let mut visual = VisualTestContext::from_window(self.window.into(), cx);
        visual.simulate_keystrokes("shift-f6");
        wait(cx, |cx| {
            self.owner.read_with(cx, |view, _| view.rename.holds(id))
        });
        visual
    }

    fn rename_text(&self, id: DocumentId, cx: &mut TestAppContext) -> String {
        self.owner.read_with(cx, |view, _| {
            view.documents
                .get(id)
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .to_string()
        })
    }
}

#[gpui::test]
fn rust_lsp_rename_prepares_previews_resyncs_and_undoes_both_files(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, true);
    fs::write(work.fixture.root.join("src/other.rs"), RUST_RENAME_CALLER).unwrap();
    let other = work.open("src/other.rs", cx);
    work.ready(cx);
    let id = work.rename_ready(cx);
    let mut visual = work.start_rename(id, cx);
    work.owner.read_with(cx, |view, _| {
        let doc = view.documents.get(id).unwrap();
        assert_eq!(doc.selections.selections[0].range(), 3..6);
    });
    assert_eq!(work.messages("textDocument/prepareRename").len(), 1);
    visual.update(|window, cx| {
        work.owner.update(cx, |view, cx| {
            view.replace_text_in_range(None, "r#type", window, cx);
        })
    });
    visual.simulate_keystrokes("enter");
    wait(cx, |cx| {
        work.owner
            .read_with(cx, |view, _| view.refactor.preview.is_some())
    });
    assert_eq!(work.rename_text(id, cx), RUST_RENAME_SOURCE);
    assert_eq!(work.rename_text(other, cx), RUST_RENAME_CALLER);
    assert!(work.messages("textDocument/didChange").is_empty());
    let apply = visual
        .debug_bounds("refactor-preview-apply")
        .unwrap()
        .center();
    crate::git_gutter_tests::click(&mut visual, apply);
    wait(cx, |_| {
        let changes = work.messages("textDocument/didChange");
        ["lib.rs", "other.rs"].iter().all(|name| {
            changes.iter().any(|message| {
                message["params"]["textDocument"]["uri"]
                    .as_str()
                    .unwrap()
                    .ends_with(name)
                    && message["params"]["contentChanges"][0]["text"] == "r#type"
            })
        })
    });
    assert_eq!(work.rename_text(id, cx), "fn r#type() { r#type(); }\n");
    assert_eq!(
        work.rename_text(other, cx),
        "fn other() { crate::r#type(); }\n"
    );
    assert_eq!(
        work.messages(RUST_RENAME)[0]["params"]["position"]["character"],
        4
    );
    work.focus_editor(cx);
    visual.simulate_keystrokes("cmd-z");
    wait(cx, |cx| work.rename_text(id, cx) == RUST_RENAME_SOURCE);
    assert_eq!(work.rename_text(other, cx), RUST_RENAME_CALLER);
    cx.quit();
}

#[gpui::test]
fn rust_lsp_rename_reports_refusal_and_cancels_on_a_new_generation(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, false);
    let id = work.rename_ready(cx);
    work.owner.update(cx, |view, _| {
        view.documents.get_mut(id).unwrap().read_only_reason = Some("Read-only fixture".into());
        assert!(!view.action_context().can_rename_symbol);
        view.documents.get_mut(id).unwrap().read_only_reason = None;
    });
    let refuse = work.fixture.root.join("refuse-rust-rename");
    fs::write(&refuse, "").unwrap();
    let mut visual = work.start_rename(id, cx);
    visual.simulate_keystrokes("n e w");
    visual.simulate_keystrokes("enter");
    wait(cx, |_| visual.debug_bounds("rename-unavailable").is_some());
    work.owner.read_with(cx, |view, _| {
        assert_eq!(
            view.symbol_rename_error(),
            Some("Choose a different Rust name")
        );
    });
    assert_eq!(work.rename_text(id, cx), RUST_RENAME_SOURCE);
    fs::remove_file(refuse).unwrap();
    let mut visual = work.start_rename(id, cx);
    visual.simulate_keystrokes("n e w");
    assert_eq!(work.rename_text(id, cx), "fn new() { new(); }\n");
    let before = work.owner.read_with(cx, |view, _| {
        let (session, connection, server) = view.web_ready_session(ServerKind::Rust).unwrap();
        session.send(crate::state::lsp::Command::Notify {
            method: "tempest-test/crash",
            params: Value::Null,
            generation: connection.generation,
        });
        (server, connection.generation)
    });
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| !view.rename.holds(id))
    });
    work.ready(cx);
    work.owner.read_with(cx, |view, _| {
        let (_, connection, server) = view.web_ready_session(ServerKind::Rust).unwrap();
        assert_eq!(server, before.0);
        assert!(connection.generation > before.1);
    });
    assert_eq!(work.rename_text(id, cx), RUST_RENAME_SOURCE);
    assert_eq!(work.messages(RUST_RENAME).len(), 1);
    assert!(work.messages("textDocument/didChange").is_empty());
    cx.quit();
}

#[gpui::test]
fn rust_lsp_rename_preserves_telex_composition(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, false);
    let id = work.rename_ready(cx);
    let mut visual = work.start_rename(id, cx);
    let mark = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| {
            work.owner.update(cx, |view, cx| {
                view.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
                assert!(view.input_composition().is_some());
            })
        });
    };
    mark(&mut visual);
    visual.simulate_keystrokes("tab");
    work.owner.read_with(cx, |view, _| {
        assert!(view.input_composition().is_some());
        assert!(view.rename.holds(id));
    });
    visual.simulate_keystrokes("escape");
    work.owner.read_with(cx, |view, _| {
        assert!(view.input_composition().is_none());
        assert!(view.rename.holds(id));
    });
    assert_eq!(work.rename_text(id, cx), RUST_RENAME_SOURCE);
    mark(&mut visual);
    visual.simulate_keystrokes("enter");
    work.owner.read_with(cx, |view, _| {
        assert!(view.input_composition().is_none());
        assert!(view.rename.holds(id));
    });
    assert_eq!(work.rename_text(id, cx), "fn tiếng() { tiếng(); }\n");
    assert!(work.messages(RUST_RENAME).is_empty());
    assert!(work.messages("textDocument/didChange").is_empty());
    cx.quit();
}

impl Workbench {
    fn draw_editor(&self, cx: &mut TestAppContext) {
        VisualTestContext::from_window(self.window.into(), cx).update(|window, app| {
            window.refresh();
            window.draw(app).clear(app);
        });
    }

    fn inlay_labels(&self, id: DocumentId, cx: &mut TestAppContext) -> Vec<String> {
        self.owner.read_with(cx, |view, _| {
            view.documents
                .get(id)
                .unwrap()
                .inlay_hints
                .snapshot()
                .on_row(0..=usize::MAX)
                .iter()
                .map(|hint| hint.label.to_string())
                .collect()
        })
    }

    fn expect_inlay_labels(&self, id: DocumentId, expected: &[&str], cx: &mut TestAppContext) {
        wait(cx, |cx| {
            self.draw_editor(cx);
            self.inlay_labels(id, cx)
                .iter()
                .map(String::as_str)
                .eq(expected.iter().copied())
        });
    }

    fn rust_inlay_response(&self, label: &str) {
        let reply = json!([{"position":{"line":0,"character":8},"kind":1,"label":label}]);
        fs::write(
            self.fixture.root.join("rust-inlay-hints.json"),
            reply.to_string(),
        )
        .unwrap();
    }

    fn set_inlay_settings(
        &self,
        cx: &mut TestAppContext,
        change: impl FnOnce(&mut crate::state::settings::Settings),
    ) {
        self.owner.update(cx, |view, cx| {
            let mut settings = view.settings.clone();
            change(&mut settings);
            view.apply_settings(Ok(settings), cx);
        });
    }
}

#[gpui::test]
fn rust_lsp_inlay_works_without_typescript_and_pauses_on_setting_or_power_save(
    cx: &mut TestAppContext,
) {
    let work = Workbench::new(cx, true, false);
    fs::remove_file(
        work.fixture
            .root
            .join("node_modules/.bin/typescript-language-server"),
    )
    .unwrap();
    work.open("script.ts", cx);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            matches!(view.lsp_status.state, Some(State::NotFound(_)))
        })
    });
    fs::write(
        work.fixture.root.join("src/lib.rs"),
        format!(
            "fn example() {{\n{}}}\n",
            "    let value = 1;\n".repeat(400)
        ),
    )
    .unwrap();
    work.rust_inlay_response(": i32");
    let rust = work.open("src/lib.rs", cx);
    work.focus_editor(cx);
    work.expect_inlay_labels(rust, &[": i32"], cx);
    let visible = work.owner.read_with(cx, |view, _| {
        view.documents
            .get(rust)
            .unwrap()
            .viewport
            .borrow()
            .visible
            .clone()
    });
    assert_eq!(visible.start, 0);
    assert!(visible.len() > 1 && visible.end < 200);
    assert_eq!(
        work.messages(INLAY_HINT)[0]["params"]["range"],
        json!({
            "start":{"line":0,"character":0},
            "end":{"line":visible.len()*2,"character":0}
        })
    );

    let requests = work.messages(INLAY_HINT).len();
    work.set_inlay_settings(cx, |settings| settings.inlay_enabled = false);
    work.expect_inlay_labels(rust, &[], cx);
    assert_eq!(work.messages(INLAY_HINT).len(), requests);
    work.set_inlay_settings(cx, |settings| settings.inlay_enabled = true);
    work.expect_inlay_labels(rust, &[": i32"], cx);
    assert_eq!(work.messages(INLAY_HINT).len(), requests + 1);

    work.owner
        .update(cx, |view, cx| view.set_power_save(true, cx));
    work.expect_inlay_labels(rust, &[], cx);
    assert_eq!(work.messages(INLAY_HINT).len(), requests + 1);
    work.owner
        .update(cx, |view, cx| view.set_power_save(false, cx));
    work.expect_inlay_labels(rust, &[": i32"], cx);
    assert_eq!(work.messages(INLAY_HINT).len(), requests + 2);
    cx.quit();
}

#[gpui::test]
fn rust_lsp_inlay_refresh_and_typescript_kind_settings_stay_scoped(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, false);
    configure_typescript(
        &work,
        json!({"inlayHintProvider": true}),
        INLAY_HINT,
        json!([{"position":{"line":0,"character":13},"kind":2,"label":"TS:"}]),
    );
    let ts = work.open("script.ts", cx);
    work.focus_editor(cx);
    work.expect_inlay_labels(ts, &["TS:"], cx);
    let ts_configurations = || {
        work.fixture
            .messages()
            .into_iter()
            .filter(|m| m["method"] == CONFIGURE)
            .count()
    };
    let before = ts_configurations();

    work.rust_inlay_response(": i32");
    let rust = work.open("src/lib.rs", cx);
    work.focus_editor(cx);
    work.expect_inlay_labels(rust, &[": i32"], cx);
    assert_eq!(ts_configurations(), before);

    work.set_inlay_settings(cx, |settings| {
        settings.inlay_parameter_names = false;
        settings.inlay_variable_types = false;
        settings.inlay_return_types = false;
        settings.inlay_enum_values = false;
    });
    work.expect_inlay_labels(ts, &[], cx);
    assert_eq!(work.inlay_labels(rust, cx), [": i32"]);
    wait(cx, |_| ts_configurations() == before + 1);

    let requests = work.messages(INLAY_HINT).len();
    work.rust_inlay_response(": u32");
    fs::write(work.fixture.root.join("refresh-rust-inlay"), "").unwrap();
    work.select(4, cx);
    work.owner
        .update(cx, |view, cx| assert!(view.show_hover(cx)));
    work.expect_inlay_labels(rust, &[": u32"], cx);
    let wire = work.fixture.root.join("rust-analyzer.jsonl");
    wait(cx, |_| {
        crate::lsp_trace::complete_records(&fs::read(&wire).unwrap()).any(|message| {
            message["id"] == "rust-inlay-refresh"
                && message.get("result").is_some_and(Value::is_null)
        })
    });
    let hints = work.messages(INLAY_HINT);
    assert_eq!(hints.len(), requests + 1);
    assert_eq!(hints[requests]["params"], hints[0]["params"]);
    assert!(work.messages(CONFIGURE).iter().all(|message| {
        message["params"]["settings"].get("typescript").is_none()
            && message["params"]["settings"].get("javascript").is_none()
    }));

    work.open("script.ts", cx);
    work.focus_editor(cx);
    work.set_inlay_settings(cx, |settings| settings.inlay_parameter_names = true);
    work.expect_inlay_labels(ts, &["TS:"], cx);
    assert_eq!(ts_configurations(), before + 2);
    work.open("src/lib.rs", cx);
    work.expect_inlay_labels(rust, &[": u32"], cx);
    assert_eq!(ts_configurations(), before + 2);
    assert_eq!(work.messages(INLAY_HINT).len(), requests + 1);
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
    work.wait_for_inlay_hints(cx);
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

#[gpui::test]
fn rust_lsp_project_switch_reaps_after_a_graceful_shutdown(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, false);
    work.open("src/lib.rs", cx);
    work.ready(cx);
    work.wait_for_inlay_hints(cx);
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
    assert_eq!(work.messages("exit").len(), 1);
    foundation(work.window, cx).read_with(cx, |view, _| {
        assert!(view.web_server_state(ServerKind::Rust).is_none());
    });
    cx.quit();
}

/// Kills a Cargo process group the test observed, so a failing run leaves no orphan.
struct CargoGroup(i32);

impl Drop for CargoGroup {
    fn drop(&mut self) {
        unsafe { libc::killpg(self.0, libc::SIGKILL) };
    }
}

#[gpui::test]
fn rust_lsp_crash_reaps_the_servers_cargo_group(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, false);
    work.open("src/lib.rs", cx);
    work.ready(cx);
    let pids = work.process_ids(cx);
    let _guard = CargoGroup(pids.1);
    assert_reaped_after_rust_crash(&work, pids, cx);
    cx.quit();
}

#[gpui::test]
fn rust_lsp_crash_reaps_the_servers_cargo_group_started_on_save(cx: &mut TestAppContext) {
    let work = Workbench::with_settings(cx, true, false, |root, _| {
        fs::write(root.join("rust-cargo-on-save"), "").unwrap();
    });
    let id = work.open("src/lib.rs", cx);
    work.ready(cx);
    assert!(!work.fixture.root.join("rust-cargo-pids").exists());
    work.owner.update(cx, |view, cx| {
        view.select_at(0, false, false, cx);
        view.edit(
            tempest_text::EditCommand::Insert("// saved\n"),
            tempest_text::EditKind::Isolated,
            cx,
        );
        view.save_document(id, cx);
    });
    let pids = work.process_ids(cx);
    let _guard = CargoGroup(pids.1);
    // The fake starts Cargo after its begin notification. Leave time for the
    // periodic snapshot to observe a group that did not exist at Ready.
    let next_snapshot = Instant::now() + Duration::from_millis(600);
    wait(cx, |_| Instant::now() >= next_snapshot);
    assert_reaped_after_rust_crash(&work, pids, cx);
    cx.quit();
}

fn assert_reaped_after_rust_crash(
    work: &Workbench,
    (server, cargo, descendant): (i32, i32, i32),
    cx: &mut TestAppContext,
) {
    let started = work.fixture.root.join("rust-analyzer-started");
    // An abrupt crash: the server gets no chance to stop its own tools.
    assert_eq!(unsafe { libc::kill(server, libc::SIGKILL) }, 0);
    wait(cx, |_| {
        fs::read_to_string(&started).is_ok_and(|pid| pid.trim() != server.to_string())
    });
    work.ready(cx);
    let deadline = Instant::now() + Duration::from_secs(3);
    while process_group_alive(cargo) && Instant::now() < deadline {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !process_group_alive(cargo),
        "Cargo group {cargo} of crashed server {server} survived"
    );
    assert_eq!(unsafe { libc::kill(descendant, 0) }, -1);
}

impl Workbench {
    fn code_action_ready(&self, case: &str, byte: usize, cx: &mut TestAppContext) -> DocumentId {
        fs::write(self.fixture.root.join("rust-code-action"), case).unwrap();
        let id = self.rename_ready(cx);
        self.select(byte, cx);
        id
    }

    fn code_action_enabled(&self, cx: &mut TestAppContext) -> bool {
        self.owner.read_with(cx, |view, _| {
            let context = view.action_context();
            assert!(context.server_ready);
            ActionId::ShowContextActions.spec().enabled(&context, true)
        })
    }

    fn open_code_action(&self, cx: &mut TestAppContext) -> VisualTestContext {
        assert!(self.code_action_enabled(cx));
        let mut visual = VisualTestContext::from_window(self.window.into(), cx);
        visual.simulate_keystrokes("alt-enter");
        wait(cx, |cx| {
            self.owner.read_with(cx, |view, _| {
                view.intentions
                    .as_ref()
                    .is_some_and(|popup| popup.list.loaded)
            })
        });
        self.owner.read_with(cx, |view, _| {
            let popup = view.intentions.as_ref().unwrap();
            assert_eq!(popup.list.selected().unwrap().title, "Repair Rust call");
        });
        visual
    }

    fn action_text(&self, cx: &mut TestAppContext) -> String {
        self.owner.read_with(cx, |view, _| {
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .to_string()
        })
    }

    fn accept_code_action(&self, cx: &mut TestAppContext) {
        let mut visual = self.open_code_action(cx);
        visual.simulate_keystrokes("enter");
        wait(cx, |cx| {
            cx.executor().advance_clock(Duration::from_millis(20));
            self.action_text(cx) == RUST_ACTION_RESULT
        });
        assert!(self.messages("workspace/executeCommand").is_empty());
    }
}

#[gpui::test]
fn rust_lsp_intentions_apply_inline_and_follow_the_active_servers_capabilities(
    cx: &mut TestAppContext,
) {
    let work = Workbench::new(cx, true, false);
    configure_typescript(
        &work,
        json!({"codeActionProvider": false}),
        CODE_ACTION,
        json!([]),
    );
    work.open("script.ts", cx);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.language_action_target(view.documents.active.unwrap())
                .is_some()
        })
    });
    work.focus_editor(cx);
    assert!(!work.code_action_enabled(cx));
    work.code_action_ready("inline", 4, cx);
    work.accept_code_action(cx);
    assert!(work.messages(RESOLVE_ACTION).is_empty());
    assert!(
        !work
            .fixture
            .messages()
            .iter()
            .any(|message| message["method"] == CODE_ACTION)
    );
    cx.quit();
}

#[gpui::test]
fn rust_lsp_intentions_resolve_an_assist_and_drop_an_unknown_client_command(
    cx: &mut TestAppContext,
) {
    let work = Workbench::new(cx, true, false);
    work.code_action_ready("unknown", 4, cx);
    work.accept_code_action(cx);
    assert_eq!(work.messages(RESOLVE_ACTION).len(), 1);
    assert!(work.messages("textDocument/prepareRename").is_empty());
    assert!(work.messages("textDocument/signatureHelp").is_empty());
    assert!(work.fixture.messages().is_empty());
    cx.quit();
}

#[gpui::test]
fn rust_lsp_intentions_start_inline_rename_after_applying_the_edit(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, false);
    let id = work.code_action_ready("rename", 4, cx);
    let mut visual = work.open_code_action(cx);
    wait(cx, |cx| {
        cx.executor().advance_clock(Duration::from_millis(20));
        work.owner.read_with(cx, |view, _| {
            matches!(
                view.intentions.as_ref().map(|popup| &popup.preview),
                Some(PreviewState::Ready(_))
            )
        })
    });
    assert!(work.messages("textDocument/prepareRename").is_empty());
    assert_eq!(work.action_text(cx), RUST_RENAME_SOURCE);
    visual.simulate_keystrokes("enter");
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| view.rename.holds(id))
    });
    assert_eq!(work.action_text(cx), RUST_ACTION_RESULT);
    let prepare = work.messages("textDocument/prepareRename");
    assert_eq!(prepare.len(), 1);
    assert_eq!(
        prepare[0]["params"]["position"],
        json!({"line": 0, "character": 4})
    );
    assert!(work.messages("workspace/executeCommand").is_empty());
    cx.quit();
}

#[gpui::test]
fn rust_lsp_intentions_show_signature_help_after_applying_the_edit(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, false);
    work.code_action_ready("signature", 15, cx);
    work.accept_code_action(cx);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.signature
                .showing
                .as_ref()
                .is_some_and(|showing| showing.help.signatures[0].label == "fn new()")
        })
    });
    let requests = work.messages("textDocument/signatureHelp");
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0]["params"]["position"],
        json!({"line": 0, "character": 15})
    );
    cx.quit();
}

#[gpui::test]
fn rust_lsp_intentions_refuse_a_stale_edit_under_a_symlink(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, true);
    work.code_action_ready("stale", 4, cx);
    let mut visual = work.open_code_action(cx);
    visual.simulate_keystrokes("enter");
    wait(cx, |cx| {
        cx.executor().advance_clock(Duration::from_millis(20));
        work.owner.read_with(cx, |view, _| {
            view.dialog
                .as_ref()
                .is_some_and(|dialog| dialog.title == "Context action failed")
        })
    });
    assert_eq!(work.action_text(cx), RUST_RENAME_SOURCE);
    work.owner.read_with(cx, |view, _| {
        assert_eq!(
            view.dialog.as_ref().unwrap().body,
            "Document version is stale: src/lib.rs"
        );
    });
    assert_eq!(work.messages(RESOLVE_ACTION).len(), 1);
    cx.quit();
}

#[gpui::test]
fn rust_lsp_intentions_pause_only_automatic_checks_in_power_save(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, false);
    work.code_action_ready("inline", 4, cx);
    let automatic = || {
        work.messages(CODE_ACTION)
            .into_iter()
            .filter(|message| message["params"]["context"]["triggerKind"] == 2)
            .count()
    };
    wait(cx, |cx| {
        cx.executor().advance_clock(Duration::from_millis(25));
        automatic() > 0
    });
    work.owner
        .update(cx, |view, cx| view.set_power_save(true, cx));
    let before = automatic();
    work.select(15, cx);
    VisualTestContext::from_window(work.window.into(), cx)
        .update(|window, cx| window.simulate_next_frame(cx));
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    work.accept_code_action(cx);
    assert_eq!(automatic(), before);
    assert!(
        work.messages(CODE_ACTION)
            .iter()
            .any(|message| { message["params"]["context"]["triggerKind"] == 1 })
    );
    cx.quit();
}

#[gpui::test]
fn rust_lsp_settings_restart_launch_and_update_configuration_in_place(cx: &mut TestAppContext) {
    let mut settings = json!({
        "rust.cargo.features": "serde, cli",
        "eslint.enabled": false,
        "problems.projectErrors": false,
    });
    let work = Workbench::with_settings(cx, true, false, |root, support| {
        let configured = root.join("custom analyzer");
        for executable in [&configured, &root.join("replacement analyzer")] {
            fs::write(executable, include_bytes!("rust_lsp/fake-rust-analyzer.py")).unwrap();
            fs::set_permissions(executable, fs::Permissions::from_mode(0o755)).unwrap();
        }
        settings["rust.analyzer.path"] = json!(configured);
        fs::write(support.join("settings.json"), settings.to_string()).unwrap();
    });
    let root = &work.fixture.root;
    let configured = settings["rust.analyzer.path"].clone();
    let replacement = root.canonicalize().unwrap().join("replacement analyzer");
    let reload = |settings: &Value, cx: &mut TestAppContext| {
        work.owner.update(cx, |view, cx| {
            let support = view.config_directory.as_ref().unwrap();
            fs::write(support.join("settings.json"), settings.to_string()).unwrap();
            let loaded = crate::foundation::read_settings(support);
            view.apply_settings(loaded, cx);
            assert!(view.settings_error.is_none());
        });
    };
    let argv = || -> Value {
        serde_json::from_slice(&fs::read(root.join("rust-analyzer-argv.json")).unwrap()).unwrap()
    };
    let received_configuration = |expected: &Value| {
        work.server_log().iter().any(|message| {
            message["id"]
                .as_str()
                .is_some_and(|id| id.starts_with("rust-config-"))
                && message["result"] == json!([expected])
        })
    };

    work.open("src/lib.rs", cx);
    work.ready(cx);
    let initial = json!({
        "checkOnSave": true,
        "check": {"command": "check"},
        "cargo": {"features": ["serde", "cli"]},
        "diagnostics": {"enable": true},
    });
    assert_eq!(argv(), json!([configured]));
    assert_eq!(
        work.messages("initialize")[0]["params"]["initializationOptions"],
        initial
    );
    wait(cx, |_| received_configuration(&initial));
    let first = work.process_ids(cx);

    settings["rust.analyzer.arguments"] = json!("--log-file 'server log'");
    fs::remove_file(root.join("rust-cargo-pids")).unwrap();
    reload(&settings, cx);
    work.ready(cx);
    let second = work.process_ids(cx);
    assert_ne!(first.0, second.0);
    assert_reaped(first);
    assert_eq!(argv(), json!([configured, "--log-file", "server log"]));
    let configuration_count = work.messages(CONFIGURE).len();

    let mut updated = initial;
    settings["rust.checkOnSave.command"] = json!("clippy");
    updated["check"]["command"] = json!("clippy");
    reload(&settings, cx);
    wait(cx, |_| received_configuration(&updated));
    assert_eq!(
        work.messages(CONFIGURE)[configuration_count]["params"]["settings"]["rust-analyzer"],
        updated
    );

    settings["rust.cargo.features"] = json!("all");
    updated["cargo"]["features"] = json!("all");
    reload(&settings, cx);
    wait(cx, |_| received_configuration(&updated));
    assert_eq!(
        work.messages(CONFIGURE)[configuration_count + 1]["params"]["settings"]["rust-analyzer"],
        updated
    );
    assert_eq!(work.process_ids(cx), second);
    assert_eq!(work.messages("initialize").len(), 2);

    settings["rust.analyzer.path"] = json!(replacement);
    fs::remove_file(root.join("rust-cargo-pids")).unwrap();
    reload(&settings, cx);
    work.ready(cx);
    assert_ne!(work.process_ids(cx).0, second.0);
    assert_reaped(second);
    assert_eq!(argv(), json!([replacement, "--log-file", "server log"]));
    assert_eq!(
        work.messages("initialize")[2]["params"]["initializationOptions"],
        updated
    );
    cx.quit();
}

fn write_rust_crate(root: &Path, directory: &str, name: &str) {
    let package = root.join(directory);
    fs::create_dir_all(package.join("src")).unwrap();
    fs::write(
        package.join("Cargo.toml"),
        format!("[package]\nname = {name:?}\nversion = '0.1.0'\n"),
    )
    .unwrap();
    fs::write(package.join("src/lib.rs"), "fn lib() {}\n").unwrap();
}

fn linked_configurations(messages: impl IntoIterator<Item = Value>) -> Vec<Value> {
    messages
        .into_iter()
        .filter(|message| message["method"] == CONFIGURE)
        .map(|message| message["params"]["settings"]["rust-analyzer"]["linkedProjects"].clone())
        .collect()
}

#[gpui::test]
fn rust_lsp_linked_projects_preserve_discovery_and_skip_workspace_members(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, true);
    let root = work.fixture.root.canonicalize().unwrap();
    write_rust_crate(&root, "backend/crates/x", "x");
    write_rust_crate(&root, "backend/crates/y", "y");
    write_rust_crate(&root, "frontend", "frontend");
    write_rust_crate(&root, "tools/crates/member", "member");
    write_rust_crate(&root, "services/backend/crates/a", "a");
    fs::write(
        root.join("services/backend/Cargo.toml"),
        "[workspace]\nmembers = ['crates/a']\n",
    )
    .unwrap();
    fs::write(
        root.join("tools/Cargo.toml"),
        "[workspace]\nmembers = ['crates/member']\n",
    )
    .unwrap();
    fs::write(
        root.join("backend/crates/x/src/other.rs"),
        "fn other() {}\n",
    )
    .unwrap();
    let linked = || linked_configurations(work.server_log());

    work.open("src/lib.rs", cx);
    work.ready(cx);
    // The standard server handshake publishes one configuration without linkedProjects.
    assert_eq!(linked(), [Value::Null]);
    work.open("frontend/src/lib.rs", cx);
    work.ready(cx);
    let member = work.open("tools/crates/member/src/lib.rs", cx);
    work.ready(cx);
    assert_eq!(linked(), [Value::Null]);

    let first = work.open("backend/crates/x/src/lib.rs", cx);
    work.ready(cx);
    let initial = json!([
        root.join("Cargo.toml"),
        root.join("backend/crates/x/Cargo.toml"),
        root.join("frontend/Cargo.toml"),
        root.join("tools/Cargo.toml"),
    ]);
    assert_eq!(linked(), [Value::Null, initial.clone()]);

    let same_crate = work.open("backend/crates/x/src/other.rs", cx);
    work.ready(cx);
    assert_eq!(linked(), [Value::Null, initial.clone()]);

    let second = work.open("backend/crates/y/src/lib.rs", cx);
    work.ready(cx);
    let both_crates = json!([
        root.join("Cargo.toml"),
        root.join("backend/crates/x/Cargo.toml"),
        root.join("backend/crates/y/Cargo.toml"),
        root.join("frontend/Cargo.toml"),
        root.join("tools/Cargo.toml"),
    ]);
    assert_eq!(
        linked(),
        [Value::Null, initial.clone(), both_crates.clone()]
    );

    work.owner.update(cx, |view, cx| {
        let mut settings = view.settings.clone();
        settings.rust_check_command = crate::state::rust_settings::CheckCommand::Clippy;
        view.apply_settings(Ok(settings), cx);
    });
    wait(cx, |_| linked().len() >= 4);
    assert_eq!(
        linked(),
        [
            Value::Null,
            initial.clone(),
            both_crates.clone(),
            both_crates.clone()
        ]
    );

    let deep_member = work.open("services/backend/crates/a/src/lib.rs", cx);
    work.ready(cx);
    let with_deep_workspace = json!([
        root.join("Cargo.toml"),
        root.join("backend/crates/x/Cargo.toml"),
        root.join("backend/crates/y/Cargo.toml"),
        root.join("frontend/Cargo.toml"),
        root.join("services/backend/Cargo.toml"),
        root.join("tools/Cargo.toml"),
    ]);
    assert_eq!(linked().last(), Some(&with_deep_workspace));

    work.open("src/lib.rs", cx);
    work.owner.update(cx, |view, cx| {
        for id in [first, same_crate, second, member, deep_member] {
            view.close_document(id, cx);
        }
        view.restart_web_language_servers(cx);
    });
    work.ready(cx);
    assert_eq!(work.messages("initialize").len(), 2);
    assert_eq!(
        linked(),
        [
            Value::Null,
            initial,
            both_crates.clone(),
            both_crates,
            with_deep_workspace,
            Value::Null
        ]
    );
    cx.quit();
}

#[gpui::test]
fn rust_lsp_linked_projects_are_cleared_on_project_switch(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, false);
    let root = work.fixture.root.canonicalize().unwrap();
    write_rust_crate(&root, "backend/crates/x", "x");
    work.open("backend/crates/x/src/lib.rs", cx);
    work.ready(cx);
    assert_eq!(
        linked_configurations(work.server_log()),
        [
            Value::Null,
            json!([
                root.join("Cargo.toml"),
                root.join("backend/crates/x/Cargo.toml")
            ])
        ]
    );
    work.wait_for_inlay_hints(cx);

    let next = root.with_file_name("next");
    fs::create_dir(&next).unwrap();
    let support = work.fixture.temp.path().join("support");
    tempest_project::TrustStore::load(&support)
        .trust(&next)
        .unwrap();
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
    let owner = foundation(work.window, cx);
    owner.update(cx, |view, cx| {
        view.run_environment = Some(work.fixture.temp.path().join("rust-bin").into_os_string());
        write_rust_crate(&next, "", "other_project");
        view.open_document(next.join("src/lib.rs"), cx);
    });
    wait(cx, |cx| {
        owner.read_with(cx, |view, _| view.web_lsp_settled())
    });
    let log = fs::read(next.join("rust-analyzer.jsonl")).unwrap();
    let mut messages = crate::lsp_trace::complete_records(&log).peekable();
    let initialize = messages.peek().unwrap();
    assert_eq!(initialize["params"]["rootUri"], path_to_uri(&next).unwrap());
    assert!(
        initialize["params"]["initializationOptions"]
            .get("linkedProjects")
            .is_none()
    );
    assert_eq!(linked_configurations(messages), [Value::Null]);
    cx.quit();
}

const RUST_FORMAT: &str = "textDocument/formatting";
const RUST_RANGE_FORMAT: &str = "textDocument/rangeFormatting";
const RUST_FORMAT_SOURCE: &str = "fn main(){let x=1;}\n";

impl Workbench {
    fn reformat_ready(&self, cx: &mut TestAppContext) -> VisualTestContext {
        cx.update(|app| app.bind_keys(crate::actions::key_bindings(app)));
        fs::write(self.fixture.root.join("src/lib.rs"), RUST_FORMAT_SOURCE).unwrap();
        self.open("src/lib.rs", cx);
        self.ready(cx);
        self.focus_editor(cx);
        VisualTestContext::from_window(self.window.into(), cx)
    }

    fn format_response(&self, edits: &[(usize, usize, &str)]) {
        let edits: Vec<_> = edits
            .iter()
            .map(|(start, end, text)| {
                json!({
                    "range": {
                        "start": {"line": 0, "character": start},
                        "end": {"line": 0, "character": end},
                    },
                    "newText": text,
                })
            })
            .collect();
        fs::write(
            self.fixture.root.join("rust-format-edits.json"),
            json!(edits).to_string(),
        )
        .unwrap();
    }

    fn reformat_enabled(&self, cx: &mut TestAppContext) -> bool {
        self.owner.read_with(cx, |view, _| {
            ActionId::ReformatCode
                .spec()
                .enabled(&view.action_context(), true)
        })
    }
}

#[gpui::test]
fn rust_lsp_reformat_applies_one_undo_step_and_surfaces_server_errors(cx: &mut TestAppContext) {
    let work = Workbench::with_settings(cx, true, false, |root, _| {
        fs::write(
            root.join("package.json"),
            r#"{"devDependencies":{"prettier":"3.9.0"}}"#,
        )
        .unwrap();
        let prettier = root.join("node_modules/.bin/prettier");
        fs::write(&prettier, "#!/bin/sh\nprintf 'wrong formatter\\n'\n").unwrap();
        fs::set_permissions(prettier, fs::Permissions::from_mode(0o755)).unwrap();
    });
    let mut visual = work.reformat_ready(cx);
    assert!(work.reformat_enabled(cx));
    work.format_response(&[(9, 10, " { "), (15, 16, " = "), (18, 19, " }")]);
    visual.simulate_keystrokes("alt-cmd-l");
    wait(cx, |cx| {
        work.action_text(cx) == "fn main() { let x = 1; }\n"
    });
    assert_eq!(work.messages(RUST_FORMAT).len(), 1);
    visual.simulate_keystrokes("cmd-z");
    assert_eq!(work.action_text(cx), RUST_FORMAT_SOURCE);

    fs::write(work.fixture.root.join("rust-format-error"), "").unwrap();
    visual.simulate_keystrokes("alt-cmd-l");
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.code_quality.notice.as_ref().is_some_and(|notice| {
                notice.0 == "Could not reformat the file. rustfmt component is missing."
            })
        })
    });
    assert_eq!(work.action_text(cx), RUST_FORMAT_SOURCE);
    assert_eq!(work.messages(RUST_FORMAT).len(), 2);
    cx.quit();
}

#[gpui::test]
fn rust_lsp_reformat_selection_requires_range_capability(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, false);
    let mut visual = work.reformat_ready(cx);
    work.select(10, cx);
    work.owner
        .update(cx, |view, cx| view.select_at(18, true, false, cx));
    assert!(!work.reformat_enabled(cx));
    visual.simulate_keystrokes("alt-cmd-l");
    assert!(work.messages(RUST_FORMAT).is_empty());
    assert!(work.messages(RUST_RANGE_FORMAT).is_empty());
    assert_eq!(work.action_text(cx), RUST_FORMAT_SOURCE);
    cx.quit();
}

#[gpui::test]
fn rust_lsp_reformat_selection_uses_advertised_range_capability(cx: &mut TestAppContext) {
    let work = Workbench::with_settings(cx, true, false, |root, _| {
        fs::write(root.join("rust-range-formatting"), "").unwrap();
    });
    let mut visual = work.reformat_ready(cx);
    work.select(10, cx);
    work.owner
        .update(cx, |view, cx| view.select_at(18, true, false, cx));
    assert!(work.reformat_enabled(cx));
    work.format_response(&[(10, 18, "let x = 1;")]);
    visual.simulate_keystrokes("alt-cmd-l");
    wait(cx, |cx| work.action_text(cx) == "fn main(){let x = 1;}\n");
    let ranges = work.messages(RUST_RANGE_FORMAT);
    assert_eq!(ranges.len(), 1);
    assert_eq!(
        ranges[0]["params"]["range"],
        json!({"start":{"line":0,"character":10},"end":{"line":0,"character":18}})
    );
    assert!(work.messages(RUST_FORMAT).is_empty());
    cx.quit();
}

#[gpui::test]
fn rust_lsp_reformat_distinguishes_inactive_server_states(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, false);
    let fake = work.fixture.temp.path().join("rust-bin/rust-analyzer");
    fs::write(
        fake,
        "#!/bin/sh\n: > rust-reformat-starting\nexec /bin/sleep 60\n",
    )
    .unwrap();
    work.owner
        .update(cx, |view, cx| view.set_power_save(true, cx));
    work.open("src/lib.rs", cx);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| view.documents_ready())
    });
    work.owner.read_with(cx, |view, _| {
        assert_eq!(
            view.rust_reformat_disabled_reason(),
            Some("rust-analyzer is not running")
        );
    });

    work.owner
        .update(cx, |view, cx| view.set_power_save(false, cx));
    wait(cx, |_| {
        work.fixture.root.join("rust-reformat-starting").exists()
    });
    work.owner.read_with(cx, |view, _| {
        assert_eq!(
            view.web_server_state(ServerKind::Rust),
            Some(&State::Starting)
        );
        assert_eq!(
            view.rust_reformat_disabled_reason(),
            Some("rust-analyzer is starting")
        );
    });
    work.owner.update(cx, |view, _| {
        view.web_lsp.scene_status = Some((
            ServerKind::Rust,
            State::Stopped("rust-analyzer exited".into()),
        ));
        assert_eq!(
            view.rust_reformat_disabled_reason(),
            Some("rust-analyzer exited")
        );
    });
    cx.quit();
}

#[gpui::test]
fn rust_lsp_reformat_missing_server_shows_the_install_hint(cx: &mut TestAppContext) {
    let work = Workbench::with_settings(cx, true, false, |root, _| {
        let bin = root.parent().unwrap().join("rust-bin");
        fs::remove_file(bin.join("rust-analyzer")).unwrap();
        let rustup = bin.join("rustup");
        fs::write(&rustup, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(rustup, fs::Permissions::from_mode(0o755)).unwrap();
    });
    work.open("src/lib.rs", cx);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            matches!(
                view.web_server_state(ServerKind::Rust),
                Some(State::NotFound(_))
            )
        })
    });
    work.focus_editor(cx);
    assert!(!work.reformat_enabled(cx));
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    visual.update(|window, cx| {
        work.owner
            .update(cx, |view, cx| view.open_palette(window, cx));
    });
    visual.simulate_input("Reformat Code");
    visual.update(|window, cx| window.simulate_next_frame(cx));
    work.owner.read_with(cx, |view, _| {
        let popup = view.popup.as_ref().unwrap();
        let row = popup
            .state
            .filtered
            .iter()
            .position(|item| popup.actions[item.index] == ActionId::ReformatCode)
            .unwrap();
        assert!(!popup.state.items[popup.state.filtered[row].index].enabled);
        assert_eq!(
            view.tooltips
                .content_for(&format!("picker-row-{row}"))
                .unwrap()
                .lines(),
            ["rust-analyzer is not installed. Run `rustup component add rust-analyzer`"]
        );
    });
    assert!(!work.fixture.root.join("rust-analyzer-started").exists());
    cx.quit();
}

#[gpui::test]
fn rust_lsp_reformat_on_save_uses_the_web_setting(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, false);
    let mut visual = work.reformat_ready(cx);
    let file = work.fixture.root.join("src/lib.rs");
    work.owner.update(cx, |view, cx| {
        view.settings.actions_on_save_reformat = true;
        assert!(!view.settings.actions_on_save_reformat_web);
        view.select_at(RUST_FORMAT_SOURCE.len(), false, false, cx);
        view.edit(
            tempest_text::EditCommand::Insert("// saved\n"),
            tempest_text::EditKind::Isolated,
            cx,
        );
    });
    work.format_response(&[(9, 19, " { let x = 1; }")]);
    visual.simulate_keystrokes("cmd-s");
    wait(cx, |_| work.messages("textDocument/didSave").len() == 1);
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "fn main(){let x=1;}\n// saved\n"
    );
    assert!(work.messages(RUST_FORMAT).is_empty());

    work.owner.update(cx, |view, cx| {
        view.settings.actions_on_save_reformat = false;
        view.settings.actions_on_save_reformat_web = true;
        view.edit(
            tempest_text::EditCommand::Insert("// formatted\n"),
            tempest_text::EditKind::Isolated,
            cx,
        );
    });
    visual.simulate_keystrokes("cmd-s");
    wait(cx, |_| work.messages("textDocument/didSave").len() == 2);
    assert_eq!(
        fs::read_to_string(file).unwrap(),
        "fn main() { let x = 1; }\n// saved\n// formatted\n"
    );
    let methods: Vec<_> = work
        .server_log()
        .into_iter()
        .filter_map(|message| match message["method"].as_str()? {
            RUST_FORMAT => Some(RUST_FORMAT),
            "textDocument/didSave" => Some("textDocument/didSave"),
            _ => None,
        })
        .collect();
    assert_eq!(
        methods,
        ["textDocument/didSave", RUST_FORMAT, "textDocument/didSave"]
    );
    cx.quit();
}

const CANCEL_FLYCHECK: &str = "rust-analyzer/cancelFlycheck";
const CLEAR_FLYCHECK: &str = "rust-analyzer/clearFlycheck";
const RUN_FLYCHECK: &str = "rust-analyzer/runFlycheck";
const DID_CHANGE: &str = "textDocument/didChange";

impl Workbench {
    fn validation_messages(&self, from: usize) -> Vec<Value> {
        self.server_log()
            .into_iter()
            .skip(from)
            .filter(|message| {
                matches!(
                    message["method"].as_str(),
                    Some(CONFIGURE | CANCEL_FLYCHECK | CLEAR_FLYCHECK | RUN_FLYCHECK | DID_CHANGE)
                )
            })
            .collect()
    }

    fn rust_connection(
        &self,
        cx: &mut TestAppContext,
    ) -> Option<(tempest_lsp::lifecycle::ServerId, u64)> {
        self.owner.read_with(cx, |view, _| {
            let (_, connection, server) = view.web_ready_session(ServerKind::Rust)?;
            Some((server, connection.generation))
        })
    }
}

#[gpui::test]
fn rust_lsp_power_save_pauses_diagnostics_and_runs_one_check_after_resync(cx: &mut TestAppContext) {
    let work = Workbench::with_settings(cx, true, false, |root, support| {
        fs::write(root.join("rust-publish-during-power-save"), "").unwrap();
        fs::write(
            support.join("settings.json"),
            r#"{"rust.checkOnSave.command":"clippy","rust.cargo.features":"serde, cli"}"#,
        )
        .unwrap();
    });
    work.open("src/other.rs", cx);
    let mut visual = work.reformat_ready(cx);
    let process = work.rust_connection(cx).unwrap();
    let root = work.fixture.root.canonicalize().unwrap();
    let has_rust_rows = |view: &Foundation| {
        let tree = view.problems_window.model.tree();
        tree.rows().iter().any(|row| {
            matches!(tree.get(&row.key), Some(ProblemNode::File { label, .. })
                if label == "src/lib.rs")
        })
    };
    visual.update(|window, cx| {
        work.owner.update(cx, |view, cx| {
            view.toggle_tool_window(ToolWindowId::Problems, window, cx);
            view.problems_window.model.tab = Tab::Project;
            view.sync_problems_window();
            assert!(has_rust_rows(view));
        });
    });
    work.focus_editor(cx);
    let from = work.server_log().len();
    work.owner.update(cx, |view, cx| {
        view.set_power_save(true, cx);
        assert!(!has_rust_rows(view));
    });
    let disabled = json!({
        "checkOnSave": false,
        "check": {"command": "clippy"},
        "cargo": {"features": ["serde", "cli"]},
        "diagnostics": {"enable": false},
    });
    wait(cx, |_| {
        work.server_log().iter().any(|message| {
            message["id"] == "rust-paused-diagnostic-barrier"
                && message["result"] == json!([disabled])
        })
    });
    let paused = work.validation_messages(from);
    assert_eq!(
        paused
            .iter()
            .map(|frame| frame["method"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [CONFIGURE, CANCEL_FLYCHECK, CLEAR_FLYCHECK]
    );
    assert_eq!(paused[0]["params"]["settings"]["rust-analyzer"], disabled);
    assert_eq!(paused[1].get("params"), Some(&Value::Null));
    assert_eq!(paused[2].get("params"), Some(&Value::Null));
    work.owner.read_with(cx, |view, _| {
        assert!(!has_rust_rows(view));
        for doc in &view.documents.tabs {
            assert!(doc.diagnostics.entries.is_empty());
            assert!(doc.held.entries.is_empty());
        }
    });
    assert_eq!(work.rust_connection(cx), Some(process));

    work.definitions(location(&root.join("src/lib.rs"), 3, 7));
    work.select(10, cx);
    visual.simulate_keystrokes("f12");
    wait(cx, |cx| work.caret_is("lib.rs", 3, cx));
    assert_eq!(work.messages("textDocument/definition").len(), 1);
    work.select(14, cx);
    visual.simulate_keystrokes("ctrl-space");
    wait(cx, |cx| {
        visual.update(|window, cx| window.simulate_next_frame(cx));
        work.owner.read_with(cx, |view, _| {
            view.documents
                .active()
                .unwrap()
                .completion
                .showing
                .as_ref()
                .is_some_and(|list| list.payload.iter().any(|item| item.label == "HashMap"))
        })
    });
    assert_eq!(work.messages("textDocument/completion").len(), 1);
    visual.simulate_keystrokes("escape");
    work.format_response(&[(9, 19, " { let x = 1; }")]);
    visual.simulate_keystrokes("alt-cmd-l");
    let formatted = "fn main() { let x = 1; }\n";
    wait(cx, |cx| work.action_text(cx) == formatted);
    assert_eq!(work.messages(RUST_FORMAT).len(), 1);

    let from = work.server_log().len();
    work.owner.update(cx, |view, cx| {
        view.set_power_save(false, cx);
        view.set_power_save(false, cx);
    });
    work.ready(cx);
    let resumed = work.validation_messages(from);
    assert_eq!(
        resumed
            .iter()
            .map(|frame| frame["method"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [CONFIGURE, DID_CHANGE, DID_CHANGE, RUN_FLYCHECK]
    );
    let mut enabled = disabled;
    enabled["checkOnSave"] = json!(true);
    enabled["diagnostics"]["enable"] = json!(true);
    assert_eq!(resumed[0]["params"]["settings"]["rust-analyzer"], enabled);
    for (path, text) in [
        ("src/lib.rs", formatted),
        ("src/other.rs", "fn other() {}\n"),
    ] {
        let uri = path_to_uri(&root.join(path)).unwrap();
        assert!(
            resumed[1..3].iter().any(|frame| {
                frame["params"]["textDocument"]["uri"] == uri
                    && frame["params"]["contentChanges"] == json!([{"text": text}])
            }),
            "missing full-text resync for {path}"
        );
    }
    assert_eq!(resumed[3]["params"], json!({"textDocument": null}));
    assert_eq!(work.messages(RUN_FLYCHECK).len(), 1);
    assert_eq!(work.rust_connection(cx), Some(process));
    assert_eq!(work.messages("initialize").len(), 1);
    work.owner
        .read_with(cx, |view, _| assert!(has_rust_rows(view)));
    cx.quit();
}

#[gpui::test]
fn rust_lsp_power_save_reapplies_paused_configuration_after_a_crash(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, false);
    let id = work.open("src/lib.rs", cx);
    work.ready(cx);
    work.owner
        .update(cx, |view, cx| view.set_power_save(true, cx));
    wait(cx, |_| work.messages(CLEAR_FLYCHECK).len() == 1);

    let before = work.rust_connection(cx).unwrap();
    let from = work.server_log().len();
    work.owner.read_with(cx, |view, _| {
        let (session, connection, _) = view.web_ready_session(ServerKind::Rust).unwrap();
        session.send(crate::state::lsp::Command::Notify {
            method: "tempest-test/crash",
            params: Value::Null,
            generation: connection.generation,
        });
    });
    wait(cx, |cx| {
        work.rust_connection(cx)
            .is_some_and(|(server, generation)| server == before.0 && generation > before.1)
            && work.messages(CLEAR_FLYCHECK).len() == 2
    });
    let reconnected: Vec<_> = work.server_log().into_iter().skip(from).collect();
    let initialize = reconnected
        .iter()
        .position(|frame| frame["method"] == "initialize")
        .unwrap();
    // Ready reapplies the stored settings after the restart handshake.
    let configure = reconnected
        .iter()
        .rposition(|frame| frame["method"] == CONFIGURE)
        .unwrap();
    let open = reconnected
        .iter()
        .position(|frame| frame["method"] == "textDocument/didOpen")
        .unwrap();
    assert!(initialize < configure && configure < open);
    let config = &reconnected[configure]["params"]["settings"]["rust-analyzer"];
    assert_eq!(config["checkOnSave"], false);
    assert_eq!(config["diagnostics"]["enable"], false);
    assert_eq!(work.messages("initialize").len(), 2);
    assert!(work.messages(RUN_FLYCHECK).is_empty());
    work.owner.read_with(cx, |view, _| {
        assert!(view.power_save());
        assert!(
            view.documents
                .get(id)
                .unwrap()
                .diagnostics
                .entries
                .is_empty()
        );
    });
    cx.quit();
}
