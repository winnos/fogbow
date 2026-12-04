use crate::{
    foundation::Foundation,
    project_switch::{build_root, install},
    state::{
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
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
    time::{Duration, Instant},
};
use tempest_lsp::{lifecycle::State, web::ServerKind};

const VUE: &str = "App.vue";
const SVELTE: &str = "Counter.svelte";
const TS: &str = "script.ts";

pub(crate) fn fake_server(binary: &str) -> PathBuf {
    static BINARIES: OnceLock<tempfile::TempDir> = OnceLock::new();
    let binaries = BINARIES.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "vue-language-server",
            "svelteserver",
            "ngserver",
            "vscode-html-language-server",
            "tailwindcss-language-server",
            "typescript-language-server",
        ] {
            let path = dir.path().join(name);
            fs::write(
                &path,
                include_bytes!("framework_lsp/fake-framework-server.py"),
            )
            .unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            assert!(
                Command::new(path)
                    .current_dir(dir.path())
                    .stdin(Stdio::null())
                    .status()
                    .unwrap()
                    .success()
            );
        }
        dir
    });
    binaries.path().join(binary)
}

pub(crate) struct Workbench {
    pub(crate) fixture: Fixture,
    pub(crate) window: WindowHandle<Root>,
    pub(crate) owner: Entity<Foundation>,
}

impl Workbench {
    pub(crate) fn new(cx: &mut TestAppContext, trusted: bool, binaries: &[&str]) -> Self {
        cx.executor().allow_parking();
        let fixture = Fixture::new(false);
        let root = fixture.root.canonicalize().unwrap();
        let support = fixture.temp.path().join("support");
        if trusted {
            tempest_project::TrustStore::load(&support)
                .trust(&root)
                .unwrap();
        }
        let sdk = root.join("node_modules/typescript/lib");
        fs::create_dir_all(&sdk).unwrap();
        fs::write(sdk.join("tsserverlibrary.js"), "").unwrap();
        for &binary in binaries {
            let path = root.join("node_modules/.bin").join(binary);
            if path.exists() {
                fs::remove_file(&path).unwrap();
            }
            symlink(fake_server(binary), path).unwrap();
        }
        let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
        for (file, sample) in [
            (VUE, "vue-sample/src/App.vue"),
            (SVELTE, "svelte-sample/src/lib/Counter.svelte"),
        ] {
            let source = fs::read_to_string(samples.join(sample)).unwrap();
            fs::write(root.join(file), format!("{source}\n<!-- FAKE_ERROR -->\n")).unwrap();
        }
        fs::write(root.join(TS), "export const k = 1;\n").unwrap();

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

    pub(crate) fn open(&self, file: &str, cx: &mut TestAppContext) -> DocumentId {
        let path = self.fixture.root.join(file);
        self.owner
            .update(cx, |view, cx| view.open_document(path, cx));
        self.owner
            .read_with(cx, |view, _| view.documents.active.unwrap())
    }

    pub(crate) fn ready(&self, cx: &mut TestAppContext) {
        wait(cx, |cx| {
            self.owner.read_with(cx, |view, _| view.web_lsp_settled())
        });
    }

    pub(crate) fn pid(&self, document: DocumentId, cx: &TestAppContext) -> i32 {
        self.owner.read_with(cx, |view, _| {
            view.web_document_server(document).unwrap().1.process_id as i32
        })
    }

    pub(crate) fn traffic(&self) -> Vec<Value> {
        crate::lsp_trace::complete_records(
            &fs::read(self.fixture.root.join("traffic.jsonl")).unwrap_or_default(),
        )
        .collect()
    }

    fn expect_status(&self, label: &str, cx: &mut TestAppContext) {
        wait(cx, |cx| {
            self.owner.read_with(cx, |view, _| {
                view.web_server_status_label().as_deref() == Some(label)
            })
        });
    }

    pub(crate) fn show_status_menu(&self, cx: &mut TestAppContext) {
        let mut visual = VisualTestContext::from_window(self.window.into(), cx);
        visual.run_until_parked();
        let segment = visual.debug_bounds("web-server-status").unwrap().center();
        crate::git_gutter_tests::click(&mut visual, segment);
        visual.run_until_parked();
        self.owner.read_with(cx, |view, _| {
            assert!(view.web_language_server_menu_visible())
        });
    }
}

fn foundation(window: WindowHandle<Root>, cx: &mut TestAppContext) -> Entity<Foundation> {
    window
        .root(cx)
        .unwrap()
        .read_with(cx, |root, _| root.view().clone().downcast().unwrap())
}

#[track_caller]
pub(crate) fn wait(
    cx: &mut TestAppContext,
    mut condition: impl FnMut(&mut TestAppContext) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        cx.run_until_parked();
        if condition(cx) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "framework language server condition did not settle"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui::test]
fn language_server_documents_synced_requires_ready_and_current_versions(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, &["typescript-language-server"]);
    let id = work.open(TS, cx);
    fs::write(
        work.fixture.root.join("other.ts"),
        "export const other = 2;\n",
    )
    .unwrap();
    let other = work.open("other.ts", cx);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.language_server_ready()
                && view.lsp_status.server.is_some_and(|server| {
                    [id, other].into_iter().all(|id| {
                        view.lsp_attached.get(&id).is_some_and(|key| {
                            view.lsp_versions.get(&(server, key.clone())).is_some_and(
                                |&(local, _)| local == view.documents.get(id).unwrap().version,
                            )
                        })
                    })
                })
        })
    });

    work.owner.update(cx, |view, _| {
        let connection = view.lsp_status.connection.take();
        assert!(!view.language_server_documents_synced());
        view.lsp_status.connection = connection;
        assert!(view.language_server_documents_synced());

        let key = view.lsp_attached.remove(&other).unwrap();
        assert!(
            !view.language_server_documents_synced(),
            "an unattached tab is not synced"
        );
        view.lsp_attached.insert(other, key.clone());

        let version_key = (view.lsp_status.server.unwrap(), key);
        let version = view.lsp_versions.remove(&version_key).unwrap();
        assert!(
            !view.language_server_documents_synced(),
            "a tab needs an acknowledgement"
        );
        view.lsp_versions.insert(version_key, version);

        view.documents.get_mut(other).unwrap().version += 1;
        assert!(
            !view.language_server_documents_synced(),
            "an old acknowledgement is insufficient"
        );
        view.documents.get_mut(other).unwrap().version -= 1;
        assert!(view.language_server_documents_synced());
    });
    cx.quit();
}

#[gpui::test]
fn a_svelte_document_attaches_and_its_diagnostics_reach_problems(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, &["svelteserver"]);
    let id = work.open(SVELTE, cx);
    work.ready(cx);
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    visual.update(|window, cx| {
        work.owner.update(cx, |view, cx| {
            view.toggle_tool_window(ToolWindowId::Problems, window, cx);
        });
    });
    work.owner.update(cx, |view, _| {
        let (_, _, _, server) = view.web_document_server(id).unwrap();
        assert!(view.documents.get(id).unwrap().diagnostics.entries.iter().any(|entry| entry.server == server));
        view.problems_window.model.tab = Tab::Project;
        view.sync_problems_window();
        let tree = view.problems_window.model.tree();
        assert!(tree.rows().iter().any(|row| matches!(tree.get(&row.key), Some(ProblemNode::Problem(problem)) if problem.diagnostic.message.contains("FAKE_ERROR"))));
    });
    cx.quit();
}

#[gpui::test]
fn a_vue_document_attaches_with_language_id_vue(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, &["vue-language-server"]);
    work.open(VUE, cx);
    work.ready(cx);
    let traffic = work.traffic();
    assert!(
        traffic
            .iter()
            .any(|event| event["method"] == "textDocument/didOpen"
                && event["params"]["textDocument"]["languageId"] == "vue")
    );
    assert!(traffic.iter().any(|event| {
        event["method"] == "initialize"
            && event["params"]["initializationOptions"]["typescript"]["tsdk"]
                .as_str()
                .is_some_and(|path| Path::new(path).join("tsserverlibrary.js").is_file())
    }));
    cx.quit();
}

#[gpui::test]
fn a_ts_document_never_reaches_a_framework_session(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, &["svelteserver"]);
    work.open(SVELTE, cx);
    work.ready(cx);
    work.open(TS, cx);
    wait(cx, |_| {
        work.fixture
            .messages()
            .iter()
            .any(|event| event["method"] == "textDocument/didOpen")
    });
    let opened = work
        .traffic()
        .into_iter()
        .filter(|event| event["method"] == "textDocument/didOpen")
        .collect::<Vec<_>>();
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0]["params"]["textDocument"]["languageId"], "svelte");
    cx.quit();
}

#[gpui::test]
fn an_untrusted_folder_shows_needs_trust_and_spawns_nothing(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, false, &["vue-language-server"]);
    work.open(VUE, cx);
    wait(cx, |cx| {
        work.owner
            .read_with(cx, |view, _| view.trust_dialog_visible())
    });
    work.owner
        .update(cx, |view, cx| view.answer_folder_trust(false, cx));
    work.expect_status("Vue · needs trust", cx);
    assert!(work.traffic().is_empty());
    assert!(!work.fixture.root.join("server.json").exists());
    cx.quit();
}

#[gpui::test]
fn nothing_installed_shows_the_install_command(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, &[]);
    work.open(SVELTE, cx);
    work.expect_status("Svelte · not installed", cx);
    work.show_status_menu(cx);
    work.owner.read_with(cx, |view, _| {
        assert!(matches!(view.web_server_state(ServerKind::Svelte), Some(State::NotFound(reason)) if reason.contains("npm i -D svelte-language-server")));
        assert!(view.menu.as_ref().unwrap().state.levels[0].rows.iter().any(|row| row.label.as_deref().is_some_and(|label| label.contains("npm i -D svelte-language-server"))));
    });
    cx.quit();
}

#[gpui::test]
fn disabling_the_setting_retires_the_session(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, &["svelteserver"]);
    let id = work.open(SVELTE, cx);
    work.ready(cx);
    let pid = work.pid(id, cx);
    work.owner.update(cx, |view, cx| {
        let settings = crate::state::settings::Settings {
            svelte_language_server: false,
            ..view.settings.clone()
        };
        view.apply_settings(Ok(settings), cx);
        assert!(view.web_document_server(id).is_none());
        assert!(
            view.documents
                .get(id)
                .unwrap()
                .diagnostics
                .entries
                .is_empty()
        );
    });
    wait(cx, |_| !process_group_alive(pid));
    work.expect_status("Svelte · disabled", cx);
    cx.quit();
}

#[gpui::test]
fn restart_replaces_the_framework_session(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, &["vue-language-server"]);
    let id = work.open(VUE, cx);
    work.ready(cx);
    let pid = work.pid(id, cx);
    work.owner
        .update(cx, |view, cx| view.restart_web_language_servers(cx));
    work.ready(cx);
    assert_ne!(work.pid(id, cx), pid);
    assert!(!process_group_alive(pid));
    cx.quit();
}

#[gpui::test]
fn quit_and_project_switch_join_the_framework_sessions(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, &["vue-language-server", "svelteserver"]);
    let mut pids = Vec::new();
    for file in [VUE, SVELTE] {
        let id = work.open(file, cx);
        work.ready(cx);
        pids.push(work.pid(id, cx));
    }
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
            view.request_project_switch(next.clone(), window, cx)
        });
    });
    wait(cx, |cx| {
        foundation(work.window, cx).read_with(cx, |view, _| {
            view.project_root.as_deref() == Some(next.as_path())
        })
    });
    assert!(pids.into_iter().all(|pid| !process_group_alive(pid)));

    let work = Workbench::new(cx, true, &["svelteserver"]);
    let id = work.open(SVELTE, cx);
    work.ready(cx);
    let pid = work.pid(id, cx);
    work.owner.update(cx, |view, cx| view.request_quit(cx));
    cx.quit();
    assert!(!process_group_alive(pid));
}

#[gpui::test]
fn power_save_hides_framework_diagnostics(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, &["svelteserver"]);
    let id = work.open(SVELTE, cx);
    work.ready(cx);
    work.owner.update(cx, |view, cx| {
        assert!(
            !view
                .documents
                .get(id)
                .unwrap()
                .diagnostics
                .entries
                .is_empty()
        );
        view.set_power_save(true, cx);
        let doc = view.documents.get(id).unwrap();
        assert!(doc.diagnostics.entries.is_empty());
        assert!(doc.held.entries.is_empty());
    });
    cx.quit();
}

#[gpui::test]
fn a_vue_template_diagnostic_from_the_vue_server_reaches_the_document(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, &["vue-language-server"]);
    let path = work.fixture.root.join(VUE);
    let source = fs::read_to_string(&path)
        .unwrap()
        .replacen("<h1>", "<h1>FAKE_ERROR ", 1);
    fs::write(&path, &source).unwrap();
    let template_end = source.find("</template>").unwrap();
    let id = work.open(VUE, cx);
    work.ready(cx);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            let Some((_, _, _, server)) = view.web_document_server(id) else {
                return false;
            };
            view.documents
                .get(id)
                .unwrap()
                .diagnostics
                .entries
                .iter()
                .any(|entry| {
                    entry.server == server
                        && entry.source.as_deref() == Some("vue-language-server")
                        && entry.message == "FAKE_ERROR"
                        && entry.range.end <= template_end
                })
        })
    });
    cx.quit();
}
