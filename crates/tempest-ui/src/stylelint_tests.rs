use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use gpui::{AnyWindowHandle, AsyncApp, Entity, TestAppContext, VisualTestContext, WindowHandle};
use gpui_component::Root;
use serde_json::{Value, json};
use tempest_lsp::{
    diagnostics::{Batch, Diagnostic},
    lifecycle::{Encoding, ServerId},
    sync::key_to_uri,
};
use tempest_process::Spec;
use tempest_text::{EditCommand, EditKind};

use crate::{
    actions,
    foundation::Foundation,
    project_switch::{build_root, install},
    state::{
        dock::ToolWindowId,
        lsp::tests::{Fixture as LanguageFixture, process_group_alive},
        stylelint::SERVER,
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};

const SOURCE: &str = "a { content: '🧪' !important; }\n";

struct Workbench {
    _fixture: LanguageFixture,
    root: PathBuf,
    next: PathBuf,
    owner: Entity<Foundation>,
    window: WindowHandle<Root>,
    app: AsyncApp,
}

impl Workbench {
    fn new(cx: &mut TestAppContext, trusted: bool, enabled: bool, configured: bool) -> Self {
        Self::with_fixture(cx, trusted, enabled, configured, SOURCE, |_| {})
    }

    fn with_fixture(
        cx: &mut TestAppContext,
        trusted: bool,
        enabled: bool,
        configured: bool,
        source: &str,
        prepare: impl FnOnce(&Path),
    ) -> Self {
        Self::build(cx, trusted, enabled, configured, source, prepare, false)
    }

    /// `linked` opens the project through a symlink beside the canonical folder.
    fn build(
        cx: &mut TestAppContext,
        trusted: bool,
        enabled: bool,
        configured: bool,
        source: &str,
        prepare: impl FnOnce(&Path),
        linked: bool,
    ) -> Self {
        cx.executor().allow_parking();
        let fixture = LanguageFixture::new(false);
        let root = fixture.root.canonicalize().unwrap();
        let support = root.parent().unwrap().join("support");
        let next = root.parent().unwrap().join("next");
        fs::create_dir(&next).unwrap();
        for name in ["a.css", "a.scss", "a.less"] {
            fs::write(root.join(name), source).unwrap();
        }
        fs::write(
            root.join("package.json"),
            r#"{"devDependencies":{"stylelint":"1"}}"#,
        )
        .unwrap();
        symlink("/usr/bin/true", root.join("node_modules/.bin/stylelint")).unwrap();
        if configured {
            fs::write(
                root.join(".stylelintrc.json"),
                r#"{"rules":{"declaration-no-important":true}}"#,
            )
            .unwrap();
        }
        prepare(&root);
        if trusted {
            tempest_project::TrustStore::load(&support)
                .trust(&root)
                .unwrap();
        }
        let command_root = root.clone();
        let path = fixture.environment.path.clone();
        let command = move || Spec {
            program: "/usr/bin/python3".into(),
            args: vec![
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("src/stylelint/fake-worker.py")
                    .into_os_string(),
            ],
            cwd: command_root.clone(),
            env: vec![("PATH".into(), path.clone())],
            env_remove: vec![],
        };
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
            app.bind_keys(actions::key_bindings(app));
            install(support.clone(), &root, |_| {}, app);
        });
        let opened = if linked {
            let link = root.parent().unwrap().join("linked-project");
            symlink(&root, &link).unwrap();
            link
        } else {
            root.clone()
        };
        let window = cx.add_window(|window, cx| {
            let owner = build_root(
                window,
                cx,
                opened.clone(),
                None,
                support,
                Ok(Default::default()),
            );
            owner.update(cx, |view, cx| {
                view.lsp_environment = fixture.environment.clone();
                view.settings.stylelint_enabled = enabled;
                view.code_quality.stylelint.command = Some(Box::new(command));
                view.open_document(opened.join("a.css"), cx);
                view.focus_editor(window, cx);
            });
            Root::new(owner, window, cx)
        });
        let owner = foundation(window, cx);
        cx.run_until_parked();
        Self {
            _fixture: fixture,
            root,
            next,
            owner,
            window,
            app: cx.to_async(),
        }
    }

    fn pids(&self) -> Vec<i32> {
        fs::read_to_string(self.root.join("stylelint-pids"))
            .unwrap_or_default()
            .lines()
            .map(|line| line.parse().unwrap())
            .collect()
    }

    fn requests(&self) -> Vec<Value> {
        fs::read_to_string(self.root.join("stylelint-requests"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    fn ready(&self, cx: &mut TestAppContext) {
        wait(cx, |cx| {
            self.owner.read_with(cx, |view, _| {
                view.stylelint_settled()
                    && view
                        .active_diagnostic_codes()
                        .contains(&"declaration-no-important".into())
            })
        });
    }

    fn type_text(&self, text: &str, cx: &mut TestAppContext) {
        self.owner.update(cx, |view, cx| {
            view.edit(EditCommand::Insert(text), EditKind::Isolated, cx)
        });
        cx.run_until_parked();
    }

    fn set_enabled(&self, enabled: bool, cx: &mut TestAppContext) {
        self.owner.update(cx, |view, cx| {
            let mut settings = view.settings.clone();
            settings.stylelint_enabled = enabled;
            view.apply_settings(Ok(settings), cx);
        });
    }
}

#[path = "stylelint_actions_tests.rs"]
mod actions_tests;

impl Drop for Workbench {
    fn drop(&mut self) {
        let exits = self.app.update(|app| {
            self.owner
                .update(app, |view, _| view.code_quality.shutdown())
        });
        futures::executor::block_on(futures::future::join_all(exits));
        for pid in self
            .pids()
            .into_iter()
            .filter(|&pid| process_group_alive(pid))
        {
            unsafe { libc::killpg(pid, libc::SIGKILL) };
        }
    }
}

fn foundation(window: WindowHandle<Root>, cx: &mut TestAppContext) -> Entity<Foundation> {
    window
        .root(cx)
        .unwrap()
        .read_with(cx, |root, _| root.view().clone().downcast().unwrap())
}

#[track_caller]
fn wait(cx: &mut TestAppContext, mut check: impl FnMut(&mut TestAppContext) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        cx.run_until_parked();
        if check(cx) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "Stylelint condition did not settle"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui::test]
fn stylelint_rows_coexist_with_css_server_and_reach_problems(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, true, true);
    work.ready(cx);
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    visual.update(|window, cx| {
        work.owner.update(cx, |view, cx| {
            let doc = view.documents.active().unwrap();
            let entries = &doc.diagnostics.entries;
            let row = entries.iter().find(|entry| entry.server == SERVER).unwrap();
            let start = SOURCE.find("!important").unwrap();
            assert_eq!(row.range, start..start + "!important".len());
            let key = doc.key().unwrap().clone();
            let diagnostic: Diagnostic = serde_json::from_value(json!({
                "range": {"start":{"line":0,"character":0},"end":{"line":0,"character":1}},
                "source":"css", "message":"CSS server diagnostic",
            }))
            .unwrap();
            let uri = key_to_uri(&key).unwrap();
            let snapshot = doc.server_snapshot().unwrap();
            view.receive_diagnostics(
                key,
                Batch {
                    server: ServerId(1),
                    uri,
                    version: Some(0),
                    diagnostics: vec![diagnostic],
                },
                doc.version,
                snapshot,
                Encoding::Utf16,
            );
            view.toggle_tool_window(ToolWindowId::Problems, window, cx);
        })
    });
    visual.run_until_parked();
    assert!(
        visual
            .debug_bounds("problems-detail-stylelint · declaration-no-important")
            .is_some()
    );
    assert!(visual.debug_bounds("problems-detail-css").is_some());
}

#[gpui::test]
fn stylelint_opens_css_scss_and_less_and_lints_on_save(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, true, true);
    work.ready(cx);
    for (index, name) in ["a.scss", "a.less"].into_iter().enumerate() {
        work.owner
            .update(cx, |view, cx| view.open_document(work.root.join(name), cx));
        wait(cx, |_| work.requests().len() == index + 2);
        assert_eq!(
            work.requests()[index + 1]["file"],
            work.root.join(name).to_str().unwrap()
        );
    }
    work.ready(cx);
    work.type_text("/* first */\n", cx);
    work.type_text("/* second */\n", cx);
    assert_eq!(work.requests().len(), 3);
    work.owner.update(cx, |view, cx| {
        view.save_document(view.documents.active.unwrap(), cx)
    });
    wait(cx, |_| work.requests().len() == 4);
    assert!(
        work.requests()[3]["text"]
            .as_str()
            .unwrap()
            .contains("/* second */")
    );
    cx.executor().advance_clock(Duration::from_secs(1));
    work.ready(cx);
    assert_eq!(work.requests().len(), 4);
}

#[gpui::test]
fn stylelint_debounces_and_drops_a_result_after_the_document_changes(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, true, true);
    work.ready(cx);
    let hold = work.root.join("hold-stylelint");
    fs::write(&hold, "").unwrap();
    work.type_text("/* first */\n", cx);
    cx.executor().advance_clock(Duration::from_millis(200));
    work.type_text("/* second */\n", cx);
    cx.executor().advance_clock(Duration::from_millis(399));
    cx.run_until_parked();
    assert_eq!(work.requests().len(), 1);
    cx.executor().advance_clock(Duration::from_millis(1));
    wait(cx, |_| work.requests().len() == 2);
    assert!(
        work.requests()[1]["text"]
            .as_str()
            .unwrap()
            .contains("/* second */")
    );
    work.type_text("/* third */\n", cx);
    let revision = work.owner.read_with(cx, |view, _| {
        view.documents.active().unwrap().diagnostics.revision
    });
    fs::remove_file(hold).unwrap();
    wait(cx, |cx| {
        work.owner
            .read_with(cx, |view, _| !view.code_quality.stylelint.lint_in_flight())
    });
    work.owner.read_with(cx, |view, _| {
        assert_eq!(
            view.documents.active().unwrap().diagnostics.revision,
            revision
        )
    });
    cx.executor().advance_clock(Duration::from_millis(400));
    work.ready(cx);
    assert_eq!(work.requests().len(), 3);
    assert!(
        work.requests()[2]["text"]
            .as_str()
            .unwrap()
            .contains("/* third */")
    );
}

#[gpui::test]
fn stylelint_starts_only_after_trust_and_enablement(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, false, false, true);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.trust_dialog_visible() && view.documents_ready()
        })
    });
    work.set_enabled(true, cx);
    cx.run_until_parked();
    assert!(work.pids().is_empty());
    work.set_enabled(false, cx);
    work.owner
        .update(cx, |view, cx| view.answer_folder_trust(true, cx));
    wait(cx, |cx| {
        work.owner
            .read_with(cx, |view, _| view.server_trust() == Some(true))
    });
    assert!(work.pids().is_empty());
    work.set_enabled(true, cx);
    work.ready(cx);
    let pid = work.pids()[0];
    work.set_enabled(false, cx);
    wait(cx, |_| !process_group_alive(pid));
    work.owner.read_with(cx, |view, _| {
        assert!(view.active_diagnostic_codes().is_empty())
    });
}

#[gpui::test]
fn stylelint_needs_both_config_and_local_install(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, true, false);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.documents_ready() && view.stylelint_settled()
        })
    });
    assert!(work.pids().is_empty());
    let bin = work.root.join("node_modules/.bin/stylelint");
    fs::remove_file(&bin).unwrap();
    fs::write(work.root.join(".stylelintrc"), "rules: {}").unwrap();
    work.owner
        .update(cx, |view, cx| view.stylelint_config_changed(cx));
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| view.stylelint_settled())
    });
    assert!(work.pids().is_empty());
    symlink("/usr/bin/true", bin).unwrap();
    work.owner
        .update(cx, |view, cx| view.stylelint_config_changed(cx));
    work.ready(cx);
}

#[gpui::test]
fn stylelint_power_save_cancels_work_and_lints_once_on_resume(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, true, true);
    work.ready(cx);
    let pid = work.pids()[0];
    let hold = work.root.join("hold-stylelint");
    fs::write(&hold, "").unwrap();
    work.type_text("/* pending */\n", cx);
    cx.executor().advance_clock(Duration::from_millis(400));
    wait(cx, |_| work.requests().len() == 2);
    work.owner.update(cx, |view, cx| {
        view.set_power_save(true, cx);
        let doc = view.documents.active().unwrap();
        assert!(
            !doc.diagnostics
                .entries
                .iter()
                .chain(doc.held.entries.iter())
                .any(|row| row.server == SERVER)
        );
        view.stylelint_config_changed(cx);
    });
    wait(cx, |_| !process_group_alive(pid));
    fs::remove_file(hold).unwrap();
    work.type_text("/* paused */\n", cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(work.requests().len(), 2);
    work.owner
        .update(cx, |view, cx| view.set_power_save(false, cx));
    work.ready(cx);
    assert_eq!(work.requests().len(), 3);
    assert!(
        work.requests()[2]["text"]
            .as_str()
            .unwrap()
            .contains("/* paused */")
    );
    assert_eq!(work.pids().len(), 2);
}

#[gpui::test]
fn quitting_reaps_the_stylelint_worker(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, true, true);
    work.ready(cx);
    let pid = work.pids()[0];
    assert_eq!(unsafe { libc::killpg(pid, libc::SIGSTOP) }, 0);
    let (quitting, handed_off) = work.owner.update(cx, |view, cx| {
        view.request_quit(cx);
        (view.quit_started, !view.child_exits.is_empty())
    });
    cx.quit();
    assert!(quitting);
    assert!(handed_off, "Cmd-Q must hand off the Stylelint exit");
    assert!(!process_group_alive(pid));
}

#[gpui::test]
fn switching_projects_reaps_the_stylelint_worker(cx: &mut TestAppContext) {
    let work = Workbench::new(cx, true, true, true);
    work.ready(cx);
    let pid = work.pids()[0];
    assert_eq!(unsafe { libc::killpg(pid, libc::SIGSTOP) }, 0);
    AnyWindowHandle::from(work.window)
        .update(cx, |_, window, cx| {
            work.owner.update(cx, |view, cx| {
                view.request_project_switch(work.next.clone(), window, cx)
            })
        })
        .unwrap();
    wait(cx, |cx| {
        foundation(work.window, cx).read_with(cx, |view, _| {
            view.project_root.as_deref() == Some(work.next.as_path())
        })
    });
    assert!(!process_group_alive(pid));
}

#[gpui::test]
fn stylelint_lints_a_stylesheet_opened_through_a_symlinked_root(cx: &mut TestAppContext) {
    let work = Workbench::build(cx, true, true, true, SOURCE, |_| {}, true);
    work.owner.read_with(cx, |view, _| {
        let opened = view.project_root.clone().unwrap();
        assert!(
            fs::symlink_metadata(&opened)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_ne!(opened, work.root);
    });
    work.ready(cx);
    assert_eq!(
        work.requests()[0]["file"],
        work.root.join("a.css").to_str().unwrap()
    );
    work.owner.read_with(cx, |view, _| {
        let doc = view.documents.active().unwrap();
        let row = doc
            .diagnostics
            .entries
            .iter()
            .find(|entry| entry.server == SERVER)
            .unwrap();
        let start = SOURCE.find("!important").unwrap();
        assert_eq!(row.range, start..start + "!important".len());
    });
}
