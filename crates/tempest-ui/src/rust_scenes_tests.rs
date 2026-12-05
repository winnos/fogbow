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
