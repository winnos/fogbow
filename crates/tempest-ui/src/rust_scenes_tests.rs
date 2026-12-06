use crate::{
    refactor_test_support::Workbench,
    state::{rust_scenes::RustScene, theme::Appearance},
    theme_adapter::ThemeAdapter,
};
use futures::FutureExt;
use gpui::TestAppContext;
use std::path::Path;
use tempest_syntax::Token;

#[gpui::test]
fn rust_scenes_highlight_settles_in_both_squall_themes(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rust-sample");
    let temporary = tempfile::tempdir().unwrap();
    let linked_root = temporary.path().join("Rust sample");
    std::os::unix::fs::symlink(fixture.canonicalize().unwrap(), &linked_root).unwrap();
    let tools = temporary.path().join("bin");
    std::fs::create_dir(&tools).unwrap();
    let path =
        std::env::join_paths([tools.as_path(), Path::new("/usr/bin"), Path::new("/bin")]).unwrap();

    for appearance in [Appearance::Dark, Appearance::Light] {
        let mut work = Workbench::new(&linked_root, cx);
        let scene = RustScene::Highlight;
        assert!(!work.read(|view, _| view.rust_scene_ready(scene)));
        work.update(|view, window, cx| {
            cx.set_global(ThemeAdapter::new(appearance));
            view.prepare_rust_scene_driver(path.clone());
            let mut probe = None;
            let resolution =
                crate::run_environment::path(view.run_environment.as_ref(), &mut probe, cx)
                    .now_or_never()
                    .expect("scene PATH should bypass the login shell");
            assert_eq!(resolution.path, path);
            assert!(!resolution.used_fallback);
            assert!(probe.is_none());
            view.arrange_rust_scene(scene, window, cx);
        });
        work.visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        work.until("Rust highlighting did not settle", |work| {
            work.read(|view, _| view.rust_scene_ready(scene))
        });
        work.read(|view, cx| {
            assert_eq!(cx.global::<ThemeAdapter>().theme.appearance, appearance);
            let doc = view.documents.active().unwrap();
            assert!(doc.matches_file_path(&work.root.join("src/lib.rs")));
            for token in [
                Token::Comment,
                Token::Keyword,
                Token::String,
                Token::Attribute,
            ] {
                assert!(doc.syntax.spans.iter().any(|span| span.token == token));
            }
            assert!(view.scene_caret_held());
            assert!(view.lsp_shutdown_started);
            assert!(view.language_server_process_id().is_none());
        });
        assert!(linked_root.join("Cargo.toml").is_file());
        assert!(linked_root.join("src/lib.rs").is_file());
    }
}

#[gpui::test]
fn rust_scenes_status_menu_settles_in_both_squall_themes(cx: &mut TestAppContext) {
    use crate::state::actions::ActionId;

    cx.executor().allow_parking();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rust-sample");
    let scene = RustScene::StatusNotInstalled;
    for appearance in [Appearance::Dark, Appearance::Light] {
        let mut work = Workbench::new(&fixture, cx);
        work.update(|view, _, cx| {
            cx.set_global(ThemeAdapter::new(appearance));
            view.prepare_rust_scene_driver("/usr/bin:/bin".into());
        });
        arrange_until_ready(&mut work, scene);
        work.read(|view, _| {
            assert_eq!(
                view.web_server_status_label().as_deref(),
                Some("Rust · not installed")
            );
            let menu = view.menu.as_ref().unwrap();
            assert!(!menu.animate);
            assert!(menu.state.levels[0].rows.iter().any(|row| {
                row.action == Some(ActionId::CopyRustAnalyzerInstallCommand) && row.enabled
            }));
        });
        work.update(|view, _, _| assert!(view.take_web_language_servers_for_shutdown().is_empty()));
        assert!(work.root.join(scene.file()).is_file());
    }
}

pub(crate) fn arrange_until_ready(work: &mut Workbench, scene: RustScene) {
    use std::time::{Duration, Instant};

    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        work.update(|view, window, cx| view.arrange_rust_scene(scene, window, cx));
        crate::web_completion_tests::frame(work);
        if work.read(|view, _| view.rust_scene_ready(scene)) {
            return;
        }
        assert!(Instant::now() < deadline, "{scene:?} did not settle");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui::test]
fn rust_scenes_completion_and_diagnostics_settle_in_both_squall_themes(cx: &mut TestAppContext) {
    use crate::{
        rust_scenes::RUST_SCENE_SERVER,
        state::{
            diagnostics::Severity,
            problems_window::{Filter, ProblemNode},
            scenes::{Step, find},
        },
    };

    cx.executor().allow_parking();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rust-sample");
    let temporary = tempfile::tempdir().unwrap();
    let linked_root = temporary.path().join("Rust sample");
    std::os::unix::fs::symlink(fixture.canonicalize().unwrap(), &linked_root).unwrap();

    for (name, scene) in [
        ("rust-completion", RustScene::Completion),
        ("rust-diagnostics", RustScene::Diagnostics),
    ] {
        let registered = find(name).unwrap();
        assert!(registered.tree_required);
        assert_eq!(
            registered.steps,
            &[Step::ShowShell, Step::MainTree, Step::Rust(scene)]
        );
        for appearance in [Appearance::Dark, Appearance::Light] {
            let mut work = Workbench::new(&linked_root, cx);
            work.update(|view, window, cx| {
                window.activate_window();
                cx.set_global(ThemeAdapter::new(appearance));
                view.prepare_rust_scene_driver("/usr/bin:/bin".into());
            });
            arrange_until_ready(&mut work, scene);
            work.read(|view, cx| {
                assert_eq!(cx.global::<ThemeAdapter>().theme.appearance, appearance);
                assert_eq!(view.web_server_status_label().as_deref(), Some("Rust"));
                assert!(view.scene_caret_held());
                assert!(view.completion_requests_settled());
                let doc = view.documents.active().unwrap();
                assert!(doc.matches_file_path(&work.root.join("src/lib.rs")));
                if scene == RustScene::Completion {
                    let list = doc.completion.showing.as_ref().unwrap();
                    let mut labels: Vec<_> = list
                        .view
                        .iter()
                        .map(|row| list.payload[row.item as usize].label.as_str())
                        .collect();
                    labels.sort_unstable();
                    assert_eq!(labels, ["render", "repeat"]);
                } else {
                    assert_eq!(doc.diagnostics.entries.len(), 2);
                    let source = doc.buffer.as_ref().unwrap().to_string();
                    for (entry, (severity, token)) in doc
                        .diagnostics
                        .entries
                        .iter()
                        .zip([(Severity::Warning, "unused"), (Severity::Error, "42")])
                    {
                        assert_eq!(entry.server, RUST_SCENE_SERVER);
                        assert_eq!(entry.severity, severity);
                        assert_eq!(&source[entry.range.clone()], token);
                    }
                    let model = &view.problems_window.model;
                    assert_eq!(model.counts.get(Filter::Errors), 1);
                    assert_eq!(model.counts.get(Filter::Warnings), 1);
                    let tree = model.tree();
                    assert_eq!(tree.rows().len(), 2);
                    assert!(tree.rows().iter().all(|row| {
                        matches!(tree.get(&row.key), Some(ProblemNode::Problem(problem))
                            if problem.document == doc.id && problem.diagnostic.server == RUST_SCENE_SERVER)
                    }));
                }
            });
            work.update(|view, _, _| {
                assert!(view.take_web_language_servers_for_shutdown().is_empty());
            });
            assert!(linked_root.join(scene.file()).is_file());
        }
    }
}

#[gpui::test]
fn rust_scenes_tests_window_settles_in_both_squall_themes(cx: &mut TestAppContext) {
    use crate::state::{
        dock::ToolWindowId,
        scenes::{Step, find},
        test_runs::RowKind,
    };
    use tempest_test::Status;

    cx.executor().allow_parking();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rust-sample");
    let support = tempfile::tempdir().unwrap();
    tempest_project::TrustStore::load(support.path())
        .trust(&fixture)
        .unwrap();
    let kind = RustScene::TestsWindow;
    let scene = find("rust-tests-window").unwrap();
    assert_eq!(
        scene.steps,
        &[Step::ShowShell, Step::MainTree, Step::Rust(kind)]
    );
    assert!(scene.tree_required);
    for appearance in [Appearance::Dark, Appearance::Light] {
        let mut work = Workbench::new(&fixture, cx);
        work.update(|view, window, cx| {
            window.activate_window();
            cx.set_global(ThemeAdapter::new(appearance));
            view.prepare_rust_scene_driver("/usr/bin:/bin".into());
            view.begin_folder_trust(support.path().to_owned(), cx);
        });
        work.until("Rust scene trust did not load", |work| {
            work.read(|view, _| view.server_trust() == Some(true))
        });
        arrange_until_ready(&mut work, kind);
        work.read(|view, cx| {
            assert_eq!(cx.global::<ThemeAdapter>().theme.appearance, appearance);
            assert!(view.dock.showing(ToolWindowId::Tests));
            assert!(!view.tests.state.running);
            assert!(view.tests_have_failures());
            assert!(view.scene_caret_held());
            let tree = view.tests.state.visible_rows();
            let tests = tree
                .rows()
                .iter()
                .filter_map(|row| tree.get(&row.key))
                .filter(|row| row.kind == RowKind::Test)
                .map(|row| (row.name.as_str(), row.status))
                .collect::<std::collections::BTreeMap<_, _>>();
            assert_eq!(
                tests,
                [
                    ("Greeting (line 7)", Status::Passed),
                    ("greets_from_the_environment", Status::Skipped),
                    ("greets_rust_by_default", Status::Failed),
                    ("greets_the_given_name", Status::Passed),
                ]
                .into()
            );
            let selected = tree.selected().unwrap();
            assert_eq!(tree.get(selected).unwrap().name, "greets_rust_by_default");
            assert!(
                view.tests
                    .state
                    .output_for(selected)
                    .console
                    .contains("assertion `left == right` failed")
            );
        });
        assert!(work.bounds("tests-console").is_some());
    }
}

#[gpui::test]
fn rust_scenes_tests_window_virtualizes_thousands_of_results(cx: &mut TestAppContext) {
    use crate::state::{dock::ToolWindowId, test_runs::LastRun};
    use gpui::ScrollStrategy;
    use tempest_test::{FileReport, Report, RunnerKind, Scope, Status, TestEvent, TestReport};

    let fixture = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(fixture.path(), cx);
    let file = work.root.join("src/lib.rs");
    work.update(|view, window, cx| {
        window.activate_window();
        window.resize(gpui::size(
            crate::theme_adapter::length(1440.),
            crate::theme_adapter::length(900.),
        ));
        let epoch = view.tests.state.begin(LastRun {
            package_dir: file.parent().unwrap().to_owned(),
            scope: Scope::All,
            options: Default::default(),
            coverage: false,
        });
        view.tests.last_runner = Some(RunnerKind::Cargo);
        view.update_test_run(
            epoch,
            Ok(TestEvent::CargoTarget {
                file: file.clone(),
                source: file.clone(),
                label: Some("app · lib app".into()),
            }),
            cx,
        );
        view.update_test_run(
            epoch,
            Ok(TestEvent::Completed {
                code: Some(0),
                signal: None,
                report: Some(Report {
                    all_files: false,
                    partial: false,
                    files: vec![FileReport {
                        path: file,
                        failed: false,
                        message: None,
                        tests: (0..3000)
                            .map(|index| TestReport {
                                names: vec![format!("cargo_test_{index:04}")],
                                status: Status::Passed,
                                line: None,
                                duration_ms: None,
                                failures: Vec::new(),
                                projects: Vec::new(),
                            })
                            .collect(),
                    }],
                }),
            }),
            cx,
        );
        view.toggle_tool_window(ToolWindowId::Tests, window, cx);
    });
    crate::web_completion_tests::frame(&mut work);
    assert_eq!(
        work.read(|view, _| view.tests.state.visible_rows().len()),
        3003
    );
    assert!(work.bounds("tests-row-3").is_some());
    assert!(work.bounds("tests-row-3002").is_none());
    work.update(|view, _, cx| {
        view.tests_panel
            .scroll
            .scroll_to_item(3002, ScrollStrategy::Nearest);
        cx.notify();
    });
    crate::web_completion_tests::frame(&mut work);
    assert!(work.bounds("tests-row-3").is_none());
    assert!(work.bounds("tests-row-3002").is_some());
}
