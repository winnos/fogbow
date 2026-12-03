use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use gpui::{AnyWindowHandle, Entity, TestAppContext, VisualTestContext, WindowHandle};
use gpui_component::Root;
use tempest_text::{EditCommand, EditKind};

use crate::{
    actions,
    foundation::Foundation,
    project_switch::{build_root, install},
    state::{problems_window::Tab, project_problems::Status, theme::Appearance},
    theme_adapter::ThemeAdapter,
};

#[gpui::test]
fn referenced_apps_use_their_own_alias_targets(cx: &mut TestAppContext) {
    let project = Project::new("", true);
    let root = &project.root;
    let compiler = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/ts-sample/node_modules/typescript");
    assert!(compiler.join("bin/tsc").is_file());
    fs::remove_dir_all(root.join("node_modules/typescript")).unwrap();
    std::os::unix::fs::symlink(compiler, root.join("node_modules/typescript")).unwrap();
    let node = tempest_process::find_executable_in(
        std::ffi::OsStr::new("node"),
        &std::env::var_os("PATH").unwrap(),
        root,
    )
    .unwrap();
    fs::remove_file(root.join("node")).unwrap();
    std::os::unix::fs::symlink(node, root.join("node")).unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"files":[],"references":[{"path":"./apps/a"},{"path":"./apps/b/tsconfig.app.json"}]}"#,
    )
    .unwrap();
    for (app, config, kind, value) in [
        ("a", "tsconfig.json", "number", "1"),
        ("b", "tsconfig.app.json", "string", "'b'"),
    ] {
        let dir = root.join("apps").join(app);
        fs::create_dir_all(dir.join("lib")).unwrap();
        fs::write(
            dir.join(config),
            r#"{"compilerOptions":{"composite":true},"include":["main.ts","lib/*.ts"]}"#,
        )
        .unwrap();
        fs::write(
            dir.join("vite.config.ts"),
            "export default { resolve: { alias: { '@': './lib' } } };",
        )
        .unwrap();
        fs::write(
            dir.join("lib/value.ts"),
            format!("export const value = {value};"),
        )
        .unwrap();
        fs::write(
            dir.join("main.ts"),
            format!("import {{ value }} from '@/value';\nconst typed: {kind} = value;\nconst issue: boolean = {value};\n"),
        )
        .unwrap();
    }
    let (_, owner) = workbench(cx, &project, None);
    wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            let check = &view.code_quality.project;
            !check.raw_problems.is_empty() || matches!(&check.problems.status, Status::Failed(_))
        })
    });
    owner.read_with(cx, |view, _| {
        let check = &view.code_quality.project;
        assert_eq!(check.problems.status, Status::Done);
        for app in ["a", "b"] {
            let file = root.join("apps").join(app).join("main.ts");
            let rows = &check.raw_problems[&Some(file)];
            assert_eq!(
                rows.iter().map(|row| row.code.as_str()).collect::<Vec<_>>(),
                ["TS2322"],
                "{app}: {rows:?}"
            );
        }
    });
}

const HOLDING_COMPILER: &str = r#"
/bin/sleep 30 &
printf '%s\n' "$$" >> launches
while [ ! -f release ]; do /bin/sleep 0.02; done
/bin/kill "$!"
wait "$!"
printf 'error TS18003: No inputs were found\n'
exit 2
"#;

pub(super) struct Project {
    _temp: tempfile::TempDir,
    root: PathBuf,
    next: PathBuf,
    support: PathBuf,
}

impl Project {
    pub(super) fn new(source: &str, trusted: bool) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path().canonicalize().unwrap();
        let root = parent.join("old");
        let next = parent.join("new");
        let support = parent.join("support");
        fs::create_dir_all(root.join("node_modules/typescript/bin")).unwrap();
        fs::create_dir(&next).unwrap();
        fs::write(root.join("tsconfig.json"), "{}").unwrap();
        fs::write(root.join("note.txt"), "original").unwrap();
        fs::write(root.join("node_modules/typescript/bin/tsc"), "").unwrap();
        let node = root.join("node");
        fs::write(&node, format!("#!/bin/sh\n{source}\n")).unwrap();
        fs::set_permissions(node, fs::Permissions::from_mode(0o755)).unwrap();
        if trusted {
            tempest_project::TrustStore::load(&support)
                .trust(&root)
                .unwrap();
        }
        Self {
            _temp: temp,
            root,
            next,
            support,
        }
    }

    pub(super) fn launches(&self) -> Vec<libc::pid_t> {
        fs::read_to_string(self.root.join("launches"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| line.parse().ok())
            .collect()
    }

    fn release(&self) {
        fs::write(self.root.join("release"), "").unwrap();
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        for pid in self.launches().into_iter().filter(|&pid| alive(pid)) {
            unsafe { libc::killpg(pid, libc::SIGKILL) };
        }
    }
}

fn alive(pid: libc::pid_t) -> bool {
    unsafe { libc::killpg(pid, 0) == 0 }
}

fn draw(window: WindowHandle<Root>, cx: &mut TestAppContext) {
    AnyWindowHandle::from(window)
        .update(cx, |_, window, cx| window.draw(cx).clear(cx))
        .unwrap();
}

fn foundation(window: WindowHandle<Root>, cx: &mut TestAppContext) -> Entity<Foundation> {
    window.root(cx).unwrap().read_with(cx, |root, _| {
        root.view().clone().downcast::<Foundation>().unwrap()
    })
}

pub(super) fn workbench(
    cx: &mut TestAppContext,
    project: &Project,
    timeout: Option<Duration>,
) -> (WindowHandle<Root>, Entity<Foundation>) {
    cx.executor().allow_parking();
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
        crate::theme_adapter::register_fonts(app);
        app.bind_keys(actions::key_bindings(app));
        install(project.support.clone(), &project.root, |_| {}, app);
    });
    let window = cx.add_window(|window, cx| {
        let view = build_root(
            window,
            cx,
            project.root.clone(),
            None,
            project.support.clone(),
            Ok(Default::default()),
        );
        view.update(cx, |view, cx| {
            view.lsp_environment.path = project.root.as_os_str().to_owned();
            view.code_quality.project.timeout = timeout;
            view.open_document(project.root.join("note.txt"), cx);
        });
        Root::new(view, window, cx)
    });
    let owner = foundation(window, cx);
    cx.run_until_parked();
    draw(window, cx);
    (window, owner)
}

pub(super) fn wait(cx: &mut TestAppContext, mut check: impl FnMut(&mut TestAppContext) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        cx.run_until_parked();
        if check(cx) {
            return;
        }
        assert!(Instant::now() < deadline, "project check did not settle");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn started(project: &Project, cx: &mut TestAppContext) -> libc::pid_t {
    wait(cx, |_| !project.launches().is_empty());
    let pid = project.launches()[0];
    assert!(alive(pid), "stub compiler exited before cancellation");
    pid
}

pub(super) fn save(
    owner: &Entity<Foundation>,
    window: WindowHandle<Root>,
    cx: &mut TestAppContext,
) {
    let revision = owner.read_with(cx, |view, _| view.documents.successful_save_revision());
    owner.update(cx, |view, cx| {
        view.edit(EditCommand::Insert("saved "), EditKind::Isolated, cx);
        view.save_document(view.documents.active.unwrap(), cx);
    });
    wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            view.documents.successful_save_revision() != revision
        })
    });
    draw(window, cx);
}

#[gpui::test]
fn a_save_during_a_check_queues_one_rerun_and_does_not_cancel(cx: &mut TestAppContext) {
    let project = Project::new(HOLDING_COMPILER, true);
    let (window, owner) = workbench(cx, &project, None);
    let first = started(&project, cx);
    save(&owner, window, cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    save(&owner, window, cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(project.launches(), [first]);
    assert!(alive(first), "a save cancelled the active compiler");

    project.release();
    wait(cx, |cx| {
        project.launches().len() == 2
            && owner.read_with(cx, |view, _| {
                view.code_quality.project.problems.status == Status::Done
            })
    });
    cx.executor().advance_clock(Duration::from_secs(2));
    draw(window, cx);
    cx.run_until_parked();
    assert_eq!(project.launches().len(), 2);
    assert!(!alive(first));
}

#[gpui::test]
fn a_save_debounces_from_the_last_completed_write(cx: &mut TestAppContext) {
    let project = Project::new(r#"printf '%s\n' "$$" >> launches"#, true);
    let (window, owner) = workbench(cx, &project, None);
    wait(cx, |cx| {
        project.launches().len() == 1
            && owner.read_with(cx, |view, _| {
                view.code_quality.project.problems.status == Status::Done
            })
    });
    save(&owner, window, cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    save(&owner, window, cx);
    cx.executor().advance_clock(Duration::from_millis(999));
    draw(window, cx);
    assert_eq!(project.launches().len(), 1);
    cx.executor().advance_clock(Duration::from_millis(1));
    wait(cx, |_| project.launches().len() == 2);
}

#[gpui::test]
fn a_timed_out_check_disables_automatic_reruns(cx: &mut TestAppContext) {
    let project = Project::new(HOLDING_COMPILER, true);
    let (window, owner) = workbench(cx, &project, Some(Duration::from_millis(500)));
    let first = started(&project, cx);
    save(&owner, window, cx);
    wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            view.code_quality.project.problems.status
                == Status::Failed("Project check stopped: it took longer than 2 minutes".into())
        })
    });
    assert!(!alive(first));
    save(&owner, window, cx);
    cx.executor().advance_clock(Duration::from_secs(2));
    draw(window, cx);
    owner.read_with(cx, |view, _| {
        assert!(matches!(
            view.code_quality.project.problems.status,
            Status::Failed(_)
        ));
    });
    assert_eq!(project.launches(), [first]);

    project.release();
    for enabled in [false, true] {
        owner.update(cx, |view, cx| {
            view.settings.project_errors = enabled;
            cx.notify();
        });
        draw(window, cx);
    }
    wait(cx, |_| project.launches().len() == 2);
}

pub(super) fn show_project_tab(
    owner: &Entity<Foundation>,
    window: WindowHandle<Root>,
    cx: &mut TestAppContext,
) -> VisualTestContext {
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.simulate_keystrokes("cmd-6");
    owner.update(&mut visual, |view, cx| {
        view.problems_window.model.tab = Tab::Project;
        cx.notify();
    });
    visual.run_until_parked();
    visual
}

#[gpui::test]
fn turning_the_setting_off_cancels_the_check_and_shows_the_off_message(cx: &mut TestAppContext) {
    let project = Project::new(HOLDING_COMPILER, true);
    let (window, owner) = workbench(cx, &project, None);
    let first = started(&project, cx);
    let mut visual = show_project_tab(&owner, window, cx);
    assert!(visual.debug_bounds("problems-project-status").is_some());
    owner.update(&mut visual, |view, cx| {
        let settings = crate::state::settings::load(
            &view.settings,
            Some(r#"{"problems.projectErrors":false}"#),
        );
        view.apply_settings(settings, cx);
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("problems-project-empty").is_some());
    owner.read_with(&visual, |view, _| {
        assert_eq!(
            view.code_quality.project.problems.status.message(),
            Some("Project check is off (problems.projectErrors)")
        );
    });
    wait(cx, |_| !alive(first));
}

#[gpui::test]
fn the_untrusted_project_tab_asks_for_trust(cx: &mut TestAppContext) {
    let project = Project::new(HOLDING_COMPILER, false);
    let (window, owner) = workbench(cx, &project, None);
    owner.update(cx, |view, cx| view.answer_folder_trust(false, cx));
    let mut visual = show_project_tab(&owner, window, cx);
    assert!(visual.debug_bounds("problems-project-empty").is_some());
    owner.read_with(&visual, |view, _| {
        assert_eq!(
            view.code_quality.project.problems.status.message(),
            Some(
                "This folder is not trusted. Reopen it and choose Trust to check the whole project."
            )
        );
    });
    assert!(project.launches().is_empty());
}

#[gpui::test]
fn answering_trust_starts_the_project_check_for_a_project_with_open_documents(
    cx: &mut TestAppContext,
) {
    let project = Project::new(HOLDING_COMPILER, false);
    let (window, owner) = workbench(cx, &project, None);
    assert!(project.launches().is_empty());
    owner.update(cx, |view, cx| {
        assert_eq!(view.documents.tabs.len(), 1);
        assert!(view.trust_dialog_visible());
        view.answer_folder_trust(true, cx);
        assert_eq!(view.server_trust(), None);
    });
    cx.run_until_parked();
    draw(window, cx);
    let pid = started(&project, cx);
    cx.quit();
    assert!(!alive(pid));
}

#[gpui::test]
fn activating_a_tsc_row_opens_the_file_at_its_line_and_column(cx: &mut TestAppContext) {
    let project = Project::new(
        r#"printf 'src/item.ts(2,9): error TS2322: Incompatible type\n'; exit 2"#,
        true,
    );
    let path = project.root.join("src/item.ts");
    fs::create_dir(path.parent().unwrap()).unwrap();
    fs::write(&path, "// heading\n// tiếng target\n").unwrap();
    let (window, owner) = workbench(cx, &project, None);
    wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            view.code_quality.project.problems.status == Status::Done
                && !view.code_quality.project.problems.rows.is_empty()
        })
    });
    let mut visual = show_project_tab(&owner, window, cx);
    visual.simulate_keystrokes("down down enter");
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.path, path);
        assert_eq!(
            doc.selections.selections[0].head,
            "// heading\n// tiếng".len()
        );
        assert!(view.action_context().editor_focused);
    });
}

#[gpui::test]
fn quitting_kills_a_running_project_check(cx: &mut TestAppContext) {
    let project = Project::new(HOLDING_COMPILER, true);
    let (_window, owner) = workbench(cx, &project, None);
    let pid = started(&project, cx);
    owner.update(cx, |view, cx| {
        view.request_quit(cx);
        assert!(view.quit_started);
        assert!(
            !view.child_exits.is_empty(),
            "Cmd-Q must hand off the compiler exit"
        );
    });
    cx.quit();
    assert!(!alive(pid));
}

#[gpui::test]
fn switching_projects_kills_the_old_project_check(cx: &mut TestAppContext) {
    let project = Project::new(HOLDING_COMPILER, true);
    let (window, owner) = workbench(cx, &project, None);
    let pid = started(&project, cx);
    AnyWindowHandle::from(window)
        .update(cx, |_, window, cx| {
            owner.update(cx, |view, cx| {
                view.request_project_switch(project.next.clone(), window, cx);
            });
        })
        .unwrap();
    draw(window, cx);
    owner.read_with(cx, |view, _| assert!(view.project_switch_waiting));
    wait(cx, |cx| {
        draw(window, cx);
        foundation(window, cx).read_with(cx, |view, _| {
            view.project_root.as_deref() == Some(project.next.as_path())
        })
    });
    assert!(!alive(pid));
}

#[gpui::test]
fn app_quit_waits_for_code_quality_exits(cx: &mut TestAppContext) {
    let project = Project::new(HOLDING_COMPILER, true);
    let (_window, owner) = workbench(cx, &project, None);
    let pid = started(&project, cx);
    let (cancel, finish) = owner.update(cx, |view, _| view.code_quality.register());
    let observed = Arc::new(AtomicBool::new(false));
    let completed = observed.clone();
    let worker = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !cancel.load(Ordering::Relaxed) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        if cancel.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(250));
            completed.store(true, Ordering::Relaxed);
        }
        let _ = finish.send(());
    });
    cx.quit();
    assert!(
        observed.load(Ordering::Relaxed),
        "app quit returned before reaping"
    );
    assert!(!alive(pid));
    worker.join().unwrap();
}

#[gpui::test]
fn an_accepted_empty_typescript_batch_suppresses_compiler_rows(cx: &mut TestAppContext) {
    use tempest_lsp::{
        diagnostics::Batch,
        lifecycle::{Encoding, ServerId},
        sync::key_to_uri,
    };

    let project = Project::new(
        r#"printf 'note.txt(1,1): error TS2322: Incompatible type\n'; exit 2"#,
        true,
    );
    let (window, owner) = workbench(cx, &project, None);
    wait(cx, |cx| {
        owner.read_with(cx, |view, _| {
            !view.code_quality.project.problems.rows.is_empty()
        })
    });
    let mut visual = show_project_tab(&owner, window, cx);
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.problems_window.model.tree().len(), 2);
        assert!(
            view.documents
                .active()
                .unwrap()
                .diagnostics
                .entries
                .is_empty()
        );
    });
    owner.update(&mut visual, |view, cx| {
        let server = ServerId(1);
        let doc = view.documents.active().unwrap();
        let key = doc.key().unwrap().clone();
        view.lsp_status.server = Some(server);
        view.receive_diagnostics(
            key.clone(),
            Batch {
                server,
                uri: key_to_uri(&key).unwrap(),
                version: None,
                diagnostics: Vec::new(),
            },
            doc.version,
            doc.buffer.as_ref().unwrap().snapshot(),
            Encoding::Utf16,
        );
        cx.notify();
    });
    draw(window, cx);
    owner.read_with(cx, |view, _| {
        assert!(view.problems_window.model.tree().is_empty());
        assert!(!view.code_quality.project.problems.rows.is_empty());
    });
    owner.update(cx, |view, _| view.lsp_epoch += 1);
    draw(window, cx);
    owner.read_with(cx, |view, _| {
        assert_eq!(view.problems_window.model.tree().len(), 2);
    });
}

#[gpui::test]
fn project_error_scenes_reach_idle_with_injected_data(cx: &mut TestAppContext) {
    use crate::{
        input::tests::setup, quality_scenes::prepare_problems_fixture,
        state::quality_scenes::QualityScene,
    };

    for kind in [QualityScene::ProjectErrors, QualityScene::Untrusted] {
        let (_text, owner, mut visual) = setup(cx, b"");
        let root = tempfile::tempdir().unwrap();
        let canonical = root.path().canonicalize().unwrap();
        prepare_problems_fixture(&canonical).unwrap();
        let arrange = |visual: &mut VisualTestContext| {
            visual.update(|window, cx| {
                owner.update(cx, |view, cx| {
                    view.arrange_quality_scene(kind, &canonical, window, cx)
                });
            });
            visual.run_until_parked();
        };
        arrange(&mut visual);
        // The arrangement waits for file and syntax jobs to finish.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            arrange(&mut visual);
            if owner.read_with(&visual, |view, _| view.quality_scene_ready(kind)) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "{kind:?} did not reach readiness"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(visual.debug_bounds("problems-project-status").is_none());
        if kind == QualityScene::Untrusted {
            assert!(visual.debug_bounds("problems-project-empty").is_some());
        }
    }
}

const FAILING_ONCE: &str = r#"
printf '%s\n' "$$" >> launches
if [ ! -f failed-once ]; then
  : > failed-once
  echo 'RangeError: Maximum call stack size exceeded' >&2
  exit 3
fi
printf 'error TS18003: No inputs were found\n'
exit 2
"#;

fn status(owner: &Entity<Foundation>, cx: &mut TestAppContext) -> Status {
    owner.read_with(cx, |view, _| {
        match &view.code_quality.project.problems.status {
            Status::Off => Status::Off,
            Status::Untrusted => Status::Untrusted,
            Status::Unavailable(reason) => Status::Unavailable(reason.clone()),
            Status::Checking => Status::Checking,
            Status::Done => Status::Done,
            Status::Failed(reason) => Status::Failed(reason.clone()),
        }
    })
}

#[gpui::test]
fn a_trusted_project_without_tsconfig_explains_why_and_spawns_nothing(cx: &mut TestAppContext) {
    let project = Project::new(HOLDING_COMPILER, true);
    fs::remove_file(project.root.join("tsconfig.json")).unwrap();
    let (window, owner) = workbench(cx, &project, None);
    wait(cx, |cx| {
        status(&owner, cx) == Status::Unavailable("No tsconfig.json at the project root".into())
    });
    let mut visual = show_project_tab(&owner, window, cx);
    assert!(visual.debug_bounds("problems-project-empty").is_some());
    assert!(visual.debug_bounds("problems-list").is_none());
    assert!(project.launches().is_empty());
}

#[gpui::test]
fn a_crashed_compiler_shows_its_reason_and_the_next_save_recovers(cx: &mut TestAppContext) {
    let project = Project::new(FAILING_ONCE, true);
    let (window, owner) = workbench(cx, &project, None);
    wait(cx, |cx| matches!(status(&owner, cx), Status::Failed(_)));
    let Status::Failed(reason) = status(&owner, cx) else {
        unreachable!()
    };
    assert!(reason.contains("Maximum call stack"), "{reason}");
    let mut visual = show_project_tab(&owner, window, cx);
    assert!(visual.debug_bounds("problems-project-empty").is_some());
    drop(visual);
    save(&owner, window, cx);
    cx.executor().advance_clock(Duration::from_secs(1));
    wait(cx, |cx| {
        status(&owner, cx) == Status::Done
            && owner.read_with(cx, |view, _| {
                view.code_quality.project.problems.rows.contains_key(&None)
            })
    });
    assert_eq!(project.launches().len(), 2);
}
