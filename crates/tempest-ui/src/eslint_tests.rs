use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use gpui::{
    AnyWindowHandle, AsyncApp, Entity, EntityInputHandler, TestAppContext, VisualTestContext,
    WindowHandle,
};
use gpui_component::Root;
use serde_json::Value;
use tempest_process::Spec;
use tempest_text::{EditCommand, EditKind, SelectionSet};

use crate::{
    actions,
    eslint::ESLINT_SERVER,
    foundation::Foundation,
    project_switch::{build_root, install},
    state::{
        diagnostics::Severity,
        dock::ToolWindowId,
        lsp::tests::{Fixture as LanguageFixture, process_group_alive},
        quality_scenes::QualityScene,
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};

const SOURCE: &str =
    "const label = '🧪', unused = n == 2;\nconst keep = 'keep';\nconst strict = n == 3;\n";

pub(super) struct Workbench {
    fixture: LanguageFixture,
    pub(super) root: PathBuf,
    next: PathBuf,
    pub(super) owner: Entity<Foundation>,
    window: WindowHandle<Root>,
    app: AsyncApp,
}

impl Workbench {
    pub(super) fn new(cx: &mut TestAppContext, config: bool, trust: bool, language: bool) -> Self {
        cx.executor().allow_parking();
        let fixture = LanguageFixture::new(false);
        let root = fixture.root.canonicalize().unwrap();
        let support = root.parent().unwrap().join("support");
        let next = root.parent().unwrap().join("next");
        fs::create_dir(&next).unwrap();
        if !language {
            fs::remove_file(root.join("node_modules/.bin/typescript-language-server")).unwrap();
        }
        fs::write(root.join("a.ts"), SOURCE).unwrap();
        fs::write(
            root.join("package.json"),
            r#"{"devDependencies":{"eslint":"1"}}"#,
        )
        .unwrap();
        std::os::unix::fs::symlink("/usr/bin/true", root.join("node_modules/.bin/eslint")).unwrap();
        if config {
            fs::write(root.join("eslint.config.mjs"), "export default [];\n").unwrap();
        }
        let worker_root = root.clone();
        let worker_path = fixture.environment.path.clone();
        let command = move || Spec {
            program: PathBuf::from("/usr/bin/python3"),
            args: vec![
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("src/eslint/fake-worker.py")
                    .into_os_string(),
            ],
            cwd: worker_root.clone(),
            env: vec![("PATH".into(), worker_path.clone())],
            env_remove: vec![],
        };
        if trust {
            tempest_project::TrustStore::load(&support)
                .trust(&root)
                .unwrap();
        }
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
            app.bind_keys(actions::key_bindings(app));
            install(support.clone(), &root, |_| {}, app);
        });
        let window = cx.add_window(|window, cx| {
            let owner = build_root(
                window,
                cx,
                root.clone(),
                None,
                support,
                Ok(Default::default()),
            );
            owner.update(cx, |view, cx| {
                view.lsp_environment = fixture.environment.clone();
                view.code_quality.eslint.command = Some(Box::new(command));
                view.open_document(root.join("a.ts"), cx);
                view.focus_editor(window, cx);
            });
            Root::new(owner, window, cx)
        });
        let owner = foundation(window, cx);
        cx.run_until_parked();
        Self {
            fixture,
            root,
            next,
            owner,
            window,
            app: cx.to_async(),
        }
    }

    fn visual(&self, cx: &TestAppContext) -> VisualTestContext {
        VisualTestContext::from_window(self.window.into(), cx)
    }

    pub(super) fn pids(&self) -> Vec<i32> {
        fs::read_to_string(self.root.join("eslint-pids"))
            .unwrap_or_default()
            .lines()
            .map(|line| line.parse().unwrap())
            .collect()
    }

    pub(super) fn requests(&self, operation: &str) -> Vec<Value> {
        fs::read_to_string(self.root.join("eslint-requests"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|request| request["op"] == operation)
            .collect()
    }

    pub(super) fn mark(&self, file: &str) {
        fs::write(self.root.join(file), "").unwrap();
    }

    pub(super) fn release(&self, file: &str) {
        fs::remove_file(self.root.join(file)).unwrap();
    }

    pub(super) fn ready(&self, cx: &mut TestAppContext) {
        wait(cx, |cx| {
            self.owner.read_with(cx, |view, _| {
                view.action_context().eslint_active
                    && view
                        .active_diagnostic_codes()
                        .contains(&"no-unused-vars".into())
            })
        });
    }

    pub(super) fn document(&self, cx: &TestAppContext) -> String {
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

    pub(super) fn type_text(&self, text: &str, cx: &mut TestAppContext) {
        self.owner.update(cx, |view, cx| {
            view.edit(EditCommand::Insert(text), EditKind::Isolated, cx)
        });
        cx.run_until_parked();
    }

    fn show_problems(&self, cx: &mut TestAppContext) -> VisualTestContext {
        let mut visual = self.visual(cx);
        visual.update(|window, cx| {
            self.owner.update(cx, |view, cx| {
                view.toggle_tool_window(ToolWindowId::Problems, window, cx);
            })
        });
        visual.run_until_parked();
        visual
    }

    fn compose(&self, cx: &mut TestAppContext) {
        self.visual(cx).update(|window, cx| {
            self.owner.update(cx, |view, cx| {
                view.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
            })
        });
    }

    pub(super) fn fix_all(&self, cx: &mut TestAppContext) {
        self.visual(cx)
            .dispatch_action(actions::FixAllEslintProblems);
        wait(cx, |_| !self.requests("fix").is_empty());
    }
}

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
            .chain(self.fixture.pids())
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
pub(super) fn wait(cx: &mut TestAppContext, mut check: impl FnMut(&mut TestAppContext) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        cx.run_until_parked();
        if check(cx) {
            return;
        }
        assert!(Instant::now() < deadline, "ESLint condition did not settle");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui::test]
fn eslint_and_typescript_diagnostics_coexist_on_one_document(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true, true, true);
    workbench.ready(cx);
    wait(cx, |cx| {
        workbench.owner.read_with(cx, |view, _| {
            let doc = view.documents.active().unwrap();
            doc.diagnostics
                .entries
                .iter()
                .any(|d| d.server != ESLINT_SERVER)
        })
    });
    workbench.owner.read_with(cx, |view, _| {
        let doc = view.documents.active().unwrap();
        let entries = &doc.diagnostics.entries;
        assert_eq!(entries.len(), 2);
        let eslint = entries
            .iter()
            .find(|entry| entry.server == ESLINT_SERVER)
            .unwrap();
        let start = SOURCE.find("unused").unwrap();
        assert_eq!(eslint.range, start..start + "unused".len());
        assert_eq!(eslint.code.as_deref(), Some("no-unused-vars"));
    });
}

#[gpui::test]
fn an_eslint_publish_replaces_only_eslint_entries(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true, true, true);
    workbench.ready(cx);
    wait(cx, |cx| {
        workbench.owner.read_with(cx, |view, _| {
            view.documents.active().unwrap().diagnostics.entries.len() == 2
        })
    });
    workbench.type_text("// eslint-ignore-file\n", cx);
    cx.executor().advance_clock(Duration::from_millis(400));
    wait(cx, |cx| {
        workbench
            .owner
            .read_with(cx, |view, _| view.active_diagnostic_codes().is_empty())
    });
    workbench.owner.read_with(cx, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.diagnostics.entries.len(), 1);
        assert_ne!(doc.diagnostics.entries[0].server, ESLINT_SERVER);
    });
}

#[gpui::test]
fn the_hover_card_shows_eslint_and_the_rule_name(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true, true, false);
    workbench.ready(cx);
    let mut visual = workbench.visual(cx);
    visual.update(|_, cx| {
        workbench
            .owner
            .update(cx, |view, cx| assert!(view.next_problem(cx)))
    });
    visual.run_until_parked();
    assert!(
        visual
            .debug_bounds("diagnostic-message-no-unused-vars")
            .is_some()
    );
    workbench.owner.read_with(&visual, |view, _| {
        let target = view.diagnostic_hover.visible().unwrap();
        assert_eq!(target.diagnostic.header_detail(), "eslint · no-unused-vars");
    });
}

#[gpui::test]
fn problems_lists_eslint_rows_with_rule_names(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true, true, false);
    workbench.ready(cx);
    let mut visual = workbench.show_problems(cx);
    assert!(
        visual
            .debug_bounds("problems-detail-eslint · no-unused-vars")
            .is_some()
    );
}

#[gpui::test]
fn a_lint_answer_for_an_older_version_is_dropped(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true, true, false);
    workbench.ready(cx);
    let revision = workbench.owner.read_with(cx, |view, _| {
        view.documents.active().unwrap().diagnostics.revision
    });
    workbench.mark("hold-lint");
    workbench.type_text("// eslint-ignore-file\n", cx);
    cx.executor().advance_clock(Duration::from_millis(400));
    wait(cx, |_| workbench.requests("lint").len() == 2);
    workbench.type_text("// edit while linting\n", cx);
    let edited = workbench.owner.read_with(cx, |view, _| {
        view.documents.active().unwrap().diagnostics.revision
    });
    assert!(edited >= revision);
    workbench.release("hold-lint");
    wait(cx, |cx| {
        workbench
            .owner
            .read_with(cx, |view, _| !view.code_quality.eslint.scheduler_running())
    });
    workbench.owner.read_with(cx, |view, _| {
        assert_eq!(
            view.documents.active().unwrap().diagnostics.revision,
            edited
        );
        assert_eq!(view.active_diagnostic_codes(), ["no-unused-vars"]);
    });
    cx.executor().advance_clock(Duration::from_millis(400));
    wait(cx, |cx| {
        workbench
            .owner
            .read_with(cx, |view, _| view.active_diagnostic_codes().is_empty())
    });
}

#[gpui::test]
fn typing_debounces_to_one_lint_of_the_latest_text(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true, true, false);
    workbench.ready(cx);
    for edit in ["a", "b", "c"] {
        workbench.type_text(edit, cx);
        cx.executor().advance_clock(Duration::from_millis(100));
    }
    cx.executor().advance_clock(Duration::from_millis(299));
    cx.run_until_parked();
    assert_eq!(workbench.requests("lint").len(), 1);
    cx.executor().advance_clock(Duration::from_millis(1));
    wait(cx, |_| workbench.requests("lint").len() >= 2);
    let requests = workbench.requests("lint");
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1]["text"], format!("abc{SOURCE}"));
}

#[gpui::test]
fn eslint_diagnostics_return_after_a_language_server_restart(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true, true, true);
    workbench.ready(cx);
    let original = workbench.pids()[0];
    workbench.owner.update(cx, |view, cx| {
        assert!(view.restart_language_server(cx));
        assert!(view.active_diagnostic_codes().is_empty());
    });
    wait(cx, |_| workbench.pids().len() == 2);
    assert!(!process_group_alive(original));
    workbench.ready(cx);
    assert!(process_group_alive(workbench.pids()[1]));
}

#[gpui::test]
fn turning_eslint_off_clears_its_diagnostics_and_stops_the_worker(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true, true, true);
    workbench.ready(cx);
    let pid = workbench.pids()[0];
    workbench.owner.update(cx, |view, cx| {
        let settings =
            crate::state::settings::load(&view.settings, Some(r#"{"eslint.enabled":false}"#));
        view.apply_settings(settings, cx);
    });
    wait(cx, |_| !process_group_alive(pid));
    workbench.owner.read_with(cx, |view, _| {
        assert!(!view.action_context().eslint_active);
        assert!(view.active_diagnostic_codes().is_empty());
        assert!(
            view.documents
                .active()
                .unwrap()
                .diagnostics
                .entries
                .iter()
                .all(|entry| entry.server != ESLINT_SERVER)
        );
    });
}

#[gpui::test]
fn an_untrusted_folder_never_starts_the_worker(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true, false, false);
    wait(cx, |cx| {
        workbench.owner.read_with(cx, |view, _| {
            view.trust_dialog_visible() && view.documents_ready()
        })
    });
    workbench.owner.update(cx, |view, cx| {
        view.answer_folder_trust(false, cx);
        view.sync_eslint(cx);
    });
    workbench.type_text("// not trusted\n", cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    workbench.owner.read_with(cx, |view, _| {
        assert_eq!(view.server_trust(), Some(false));
        assert!(view.settings.eslint_enabled);
        assert_eq!(
            view.canonical_file_operation_root.as_ref(),
            Some(&workbench.root)
        );
        assert!(!view.code_quality.eslint.tracks_project());
        assert!(view.eslint_worker_pid().is_none());
        assert!(!view.action_context().eslint_active);
    });
    assert!(workbench.pids().is_empty());
}

#[gpui::test]
fn a_project_without_an_eslint_config_starts_no_worker(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, false, true, false);
    wait(cx, |cx| {
        workbench.owner.read_with(cx, |view, _| {
            view.documents_ready()
                && view.server_trust() == Some(true)
                && !view.code_quality.eslint.scheduler_running()
        })
    });
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    workbench.owner.read_with(cx, |view, _| {
        assert!(view.eslint_worker_pid().is_none());
        assert!(!view.action_context().eslint_active);
    });
    assert!(workbench.pids().is_empty());
}

#[gpui::test]
fn a_config_error_appears_as_one_eslint_error_in_problems(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true, true, false);
    workbench.mark("invalid-config");
    workbench.type_text("// retry\n", cx);
    cx.executor().advance_clock(Duration::from_millis(400));
    wait(cx, |cx| {
        workbench.owner.read_with(cx, |view, _| {
            view.documents
                .active()
                .unwrap()
                .diagnostics
                .entries
                .iter()
                .any(|d| d.message == "Invalid ESLint config")
        })
    });
    let mut visual = workbench.show_problems(cx);
    assert!(visual.debug_bounds("problems-detail-eslint").is_some());
    workbench.owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.diagnostics.entries.len(), 1);
        let diagnostic = &doc.diagnostics.entries[0];
        assert_eq!(diagnostic.range, 0..0);
        assert_eq!(diagnostic.severity, Severity::Error);
        assert_eq!(diagnostic.server, ESLINT_SERVER);
    });
}

#[gpui::test]
fn fix_all_applies_the_fix_as_one_undo_step(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true, true, false);
    workbench.ready(cx);
    workbench.owner.update(cx, |view, _| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.breakpoints.toggle(1);
        doc.selections = SelectionSet::caret(SOURCE.find("keep").unwrap());
    });
    workbench.fix_all(cx);
    let expected = SOURCE.replace(" == ", " === ");
    wait(cx, |cx| workbench.document(cx) == expected);
    workbench.owner.read_with(cx, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.breakpoints.at(1).is_some());
        assert_eq!(
            doc.selections,
            SelectionSet::caret(expected.find("keep").unwrap())
        );
    });
    workbench.visual(cx).dispatch_action(actions::Undo);
    assert_eq!(workbench.document(cx), SOURCE);
}

#[gpui::test]
fn fix_all_is_discarded_when_the_document_changed_while_fixing(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true, true, false);
    workbench.ready(cx);
    workbench.mark("hold-fix");
    workbench.fix_all(cx);
    workbench.type_text("// typing\n", cx);
    workbench.release("hold-fix");
    assert_changed_notice(&workbench, cx);
    assert_eq!(workbench.document(cx), format!("// typing\n{SOURCE}"));
}

#[gpui::test]
fn fix_all_during_a_composition_commits_it_first(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true, true, false);
    workbench.ready(cx);
    workbench.compose(cx);
    workbench.fix_all(cx);
    assert_eq!(
        workbench.requests("fix")[0]["text"],
        format!("tiếng{SOURCE}")
    );
    wait(cx, |cx| {
        workbench.document(cx) == format!("tiếng{}", SOURCE.replace(" == ", " === "))
    });
    workbench
        .owner
        .read_with(cx, |view, _| assert!(view.composition().is_none()));
}

#[gpui::test]
fn fix_all_composition_started_while_waiting_is_not_overwritten(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true, true, false);
    workbench.ready(cx);
    workbench.mark("hold-fix");
    workbench.fix_all(cx);
    workbench.compose(cx);
    workbench.release("hold-fix");
    assert_changed_notice(&workbench, cx);
    assert_eq!(workbench.document(cx), SOURCE);
    workbench.owner.read_with(cx, |view, _| {
        assert_eq!(view.composition().unwrap().text, "tiếng")
    });
}

fn assert_changed_notice(workbench: &Workbench, cx: &mut TestAppContext) {
    wait(cx, |cx| {
        workbench.owner.read_with(cx, |view, _| {
            view.code_quality
                .notice
                .as_ref()
                .is_some_and(|(text, _)| text == "ESLint fixes were not applied: the file changed")
        })
    });
    assert!(
        workbench
            .visual(cx)
            .debug_bounds("quality-status")
            .is_some()
    );
}

#[gpui::test]
fn quitting_reaps_the_eslint_worker(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true, true, false);
    workbench.ready(cx);
    let pid = workbench.pids()[0];
    let (quitting, handed_off) = workbench.owner.update(cx, |view, cx| {
        view.request_quit(cx);
        (view.quit_started, !view.child_exits.is_empty())
    });
    cx.quit();
    assert!(quitting);
    assert!(handed_off, "Cmd-Q must hand off the ESLint exit");
    assert!(!process_group_alive(pid));
}

#[gpui::test]
fn switching_projects_reaps_the_eslint_worker(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true, true, false);
    workbench.ready(cx);
    let pid = workbench.pids()[0];
    let window = AnyWindowHandle::from(workbench.window);
    window
        .update(cx, |_, window, cx| {
            workbench.owner.update(cx, |view, cx| {
                view.request_project_switch(workbench.next.clone(), window, cx);
            })
        })
        .unwrap();
    wait(cx, |cx| {
        foundation(workbench.window, cx).read_with(cx, |view, _| {
            view.project_root.as_deref() == Some(workbench.next.as_path())
        })
    });
    assert!(!process_group_alive(pid));
}

#[gpui::test]
fn answering_trust_starts_eslint_and_the_project_check_for_open_documents(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true, false, false);
    fs::create_dir_all(workbench.root.join("node_modules/typescript/bin")).unwrap();
    workbench.mark("node_modules/typescript/bin/tsc");
    fs::write(workbench.root.join("tsconfig.json"), "{}").unwrap();
    let node = workbench.root.join("node_modules/.bin/node");
    fs::write(
        &node,
        "#!/bin/sh\nprintf 'error TS18003: No inputs were found\\n'\nexit 2\n",
    )
    .unwrap();
    fs::set_permissions(node, fs::Permissions::from_mode(0o755)).unwrap();
    wait(cx, |cx| {
        workbench.owner.read_with(cx, |view, _| {
            view.trust_dialog_visible() && view.documents_ready()
        })
    });
    assert!(workbench.pids().is_empty());
    workbench.owner.update(cx, |view, cx| {
        view.answer_folder_trust(true, cx);
        assert_eq!(view.server_trust(), None);
    });
    workbench.ready(cx);
    wait(cx, |cx| {
        workbench.owner.read_with(cx, |view, _| {
            view.code_quality
                .project
                .problems
                .rows
                .values()
                .flatten()
                .any(|row| row.code == "TS18003")
        })
    });
}

#[gpui::test]
fn eslint_stays_stopped_and_reports_the_reason_after_two_crashes(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true, true, false);
    workbench.ready(cx);
    let first = workbench.pids()[0];
    assert_eq!(unsafe { libc::killpg(first, libc::SIGKILL) }, 0);
    wait(cx, |_| !process_group_alive(first));
    assert_eq!(workbench.pids(), [first]);

    workbench.type_text("// request a fresh lint\n", cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    wait(cx, |_| {
        workbench.pids().len() == 2 && workbench.requests("lint").len() == 2
    });
    let second = workbench.pids()[1];
    assert_eq!(unsafe { libc::killpg(second, libc::SIGKILL) }, 0);
    wait(cx, |cx| {
        workbench
            .owner
            .read_with(cx, |view, _| view.code_quality.eslint.stopped.is_some())
    });
    assert!(
        workbench
            .visual(cx)
            .debug_bounds("quality-status")
            .is_some()
    );
    workbench.owner.read_with(cx, |view, _| {
        assert!(view.active_diagnostic_codes().is_empty())
    });
    workbench.type_text("// edit after ESLint stopped\n", cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(workbench.pids().len(), 2);
}

#[gpui::test]
fn saving_the_eslint_config_invalidates_the_running_instance(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, true, true, false);
    workbench.ready(cx);
    workbench.owner.update(cx, |view, cx| {
        view.open_document(workbench.root.join("eslint.config.mjs"), cx)
    });
    wait(cx, |cx| {
        workbench
            .owner
            .read_with(cx, |view, _| view.documents_ready())
    });
    workbench.type_text("// changed config\n", cx);
    workbench.owner.update(cx, |view, cx| {
        view.save_document(view.documents.active.unwrap(), cx)
    });
    wait(cx, |_| {
        workbench.requests("lint").iter().skip(1).any(|request| {
            Path::new(request["file"].as_str().unwrap())
                .file_name()
                .unwrap()
                == "a.ts"
                && request["reset"] == true
        })
    });
    assert_eq!(workbench.pids().len(), 1);
}

#[gpui::test]
fn eslint_visual_scenes_use_injected_rows_and_reach_readiness(cx: &mut TestAppContext) {
    let workbench = Workbench::new(cx, false, true, false);
    for (kind, directory, selector) in [
        (
            QualityScene::EslintHover,
            "hover",
            "diagnostic-message-no-unused-vars",
        ),
        (
            QualityScene::EslintProblems,
            "problems",
            "problems-detail-eslint · no-unused-vars",
        ),
        (QualityScene::Notice, "notice", "quality-status"),
    ] {
        workbench.owner.update(cx, |view, _| {
            for id in view.open_document_ids() {
                view.documents.close(id);
            }
        });
        let root = workbench.next.join(directory);
        fs::create_dir(&root).unwrap();
        crate::quality_scenes::prepare_problems_fixture(&root).unwrap();
        wait(cx, |cx| {
            workbench.visual(cx).update(|window, cx| {
                workbench.owner.update(cx, |view, cx| {
                    if !view.quality_scene_ready(kind) {
                        view.arrange_quality_scene(kind, &root, window, cx);
                    }
                    view.quality_scene_ready(kind)
                })
            })
        });
        cx.run_until_parked();
        assert!(
            workbench.visual(cx).debug_bounds(selector).is_some(),
            "{kind:?}"
        );
    }
    assert!(workbench.pids().is_empty());
}
