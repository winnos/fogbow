use crate::{
    refactor_test_support::Workbench,
    state::scenes::{SCENES, Step},
};

#[gpui::test]
fn the_scaffold_sets_the_seeded_flag(cx: &mut gpui::TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.update(|view, _, _| {
        assert!(!view.web_lsp.seeded_features);
        view.prepare_python_scene_driver();
        assert!(view.web_lsp.seeded_features);
    });
}

#[test]
fn every_python_scene_uses_the_project_tree_and_the_driver_hook() {
    for scene in SCENES {
        let named = scene.name.starts_with("py-")
            || matches!(
                scene.name,
                "toml-structure" | "yaml-structure" | "md-structure"
            );
        let hooked = scene
            .steps
            .iter()
            .any(|step| matches!(step, Step::Python(_)));
        assert_eq!(named, hooked, "{}", scene.name);
        if hooked {
            assert!(scene.tree_required, "{}", scene.name);
            assert!(
                matches!(
                    scene.steps,
                    [Step::ShowShell, Step::MainTree, Step::Python(_)]
                ),
                "{}",
                scene.name
            );
        }
    }
}

#[gpui::test]
fn the_editor_scene_reaches_idle_with_python_highlights_and_a_fold(cx: &mut gpui::TestAppContext) {
    use crate::tree::TreeScene;
    use tempest_syntax::Token;

    let scene = crate::state::python_scenes::PythonScene::Editor;
    let source = include_str!("../../../fixtures/python-sample/src/app/models.py");
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(scene.file());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, source).unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.update(|view, window, cx| {
        view.prepare_python_scene_driver();
        view.arrange_tree(TreeScene::Python(scene.file()), cx);
        view.arrange_python_scene(scene, window, cx);
    });
    work.until("the Python editor did not finish highlighting", |work| {
        work.read(|view, cx| view.tree_scene_ready(cx) && view.web_document_ready(scene.file()))
    });
    work.update(|view, window, cx| view.arrange_python_scene(scene, window, cx));
    work.until("the folded Python editor did not settle", |work| {
        work.read(|view, _| view.python_scene_ready(scene))
    });
    work.read(|view, _| {
        assert!(
            view.scene_caret_held(),
            "the editor caret is still blinking"
        );
        let document = view.documents.active().unwrap();
        for (text, offset, token) in [
            ("class Model", 0, Token::Keyword),
            ("@dataclass", 0, Token::Function),
            ("def baseline", 4, Token::Function),
            ("model:", 0, Token::String),
        ] {
            let range = source.find(text).unwrap() + offset;
            assert!(
                document
                    .syntax
                    .spans
                    .iter()
                    .any(|span| span.token == token && span.range.contains(&range)),
                "{text}"
            );
        }
        let buffer = document.buffer.as_ref().unwrap();
        let caret = source.find("def baseline(").unwrap();
        let last = source.find("return cls(DEFAULT_NAME)").unwrap();
        assert_eq!(
            document.folds.outer_header(buffer.byte_to_line(last)),
            Some(buffer.byte_to_line(caret))
        );
    });
}

#[gpui::test]
fn the_ruff_scene_opens_the_quick_fix_with_a_seeded_diagnostic(cx: &mut gpui::TestAppContext) {
    use crate::{state::python_scenes::PythonScene, tree::TreeScene};
    use tempest_lsp::web::ServerKind;

    let scene = PythonScene::RuffDiagnostics;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(scene.file());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        path,
        include_str!("../../../fixtures/python-sample/src/app/main.py"),
    )
    .unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.update(|view, window, cx| {
        view.prepare_python_scene_driver();
        view.arrange_tree(TreeScene::Python(scene.file()), cx);
        view.arrange_python_scene(scene, window, cx);
    });
    work.until("the Python fixture did not open", |work| {
        work.read(|view, cx| view.tree_scene_ready(cx) && view.web_document_ready(scene.file()))
    });
    work.update(|view, window, cx| view.arrange_python_scene(scene, window, cx));
    work.until("the Ruff scene did not settle", |work| {
        work.read(|view, _| view.python_scene_ready(scene))
    });
    work.read(|view, _| {
        assert_eq!(view.active_diagnostic_codes(), ["F401"]);
        assert_eq!(
            view.intentions
                .as_ref()
                .unwrap()
                .list
                .selected()
                .unwrap()
                .title,
            "Remove unused import"
        );
        assert!(view.web_server_state(ServerKind::Ruff).is_none());
    });
}

#[gpui::test]
fn the_pytest_scene_reaches_idle_with_three_parameter_cases(cx: &mut gpui::TestAppContext) {
    use crate::{python_tests::tests::SAMPLE, state::python_scenes::PythonScene, tree::TreeScene};
    let scene = PythonScene::Tests;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(scene.file());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, SAMPLE).unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.update(|view, window, cx| {
        view.prepare_python_scene_driver();
        view.arrange_tree(TreeScene::Python(scene.file()), cx);
        view.arrange_python_scene(scene, window, cx);
    });
    work.until("the pytest file did not open", |work| {
        work.read(|view, cx| view.tree_scene_ready(cx) && view.web_document_ready(scene.file()))
    });
    work.update(|view, window, cx| view.arrange_python_scene(scene, window, cx));
    work.until("the pytest scene did not settle", |work| {
        work.read(|view, _| view.python_scene_ready(scene))
    });
    work.read(|view, _| {
        assert!(!view.tests.state.running);
        assert!(view.tests.requests.is_empty());
        assert!(view.tests_have_failures());
        let key = view.tests.state.visible_rows().selected().unwrap();
        assert_eq!(key.last().map(String::as_str), Some("[3-7]"));
    });
}

#[gpui::test]
fn the_structure_scene_reaches_idle_in_both_squall_themes(cx: &mut gpui::TestAppContext) {
    use crate::{
        state::{python_scenes::PythonScene, theme::Appearance},
        theme_adapter::ThemeAdapter,
        tree::TreeScene,
    };

    let scene = PythonScene::Structure;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(scene.file());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        path,
        include_str!("../../../fixtures/python-sample/src/app/models.py"),
    )
    .unwrap();
    for theme in [Appearance::Dark, Appearance::Light] {
        let mut work = Workbench::new(root.path(), cx);
        work.visual
            .update(|_, cx| cx.set_global(ThemeAdapter::new(theme)));
        work.update(|view, window, cx| {
            view.prepare_python_scene_driver();
            view.arrange_tree(TreeScene::Python(scene.file()), cx);
            view.arrange_python_scene(scene, window, cx);
        });
        work.until("the Python Structure file did not open", |work| {
            work.read(|view, cx| view.tree_scene_ready(cx) && view.web_document_ready(scene.file()))
        });
        work.update(|view, window, cx| view.arrange_python_scene(scene, window, cx));
        work.until("the Python Structure scene did not settle", |work| {
            work.read(|view, _| view.python_scene_ready(scene))
        });
        assert!(work.bounds("structure-list").is_some());
        work.read(|view, _| {
            let outline = &view.active_outline().1.unwrap().data;
            assert!(outline.nodes.iter().any(|node| node.name == "baseline"));
            assert!(
                outline
                    .nodes
                    .iter()
                    .any(|node| node.name == "DEFAULT_STEPS")
            );
        });
    }
}

#[gpui::test]
fn the_data_format_scenes_reach_idle_in_both_squall_themes(cx: &mut gpui::TestAppContext) {
    use crate::{
        state::{python_scenes::PythonScene, theme::Appearance},
        theme_adapter::ThemeAdapter,
        tree::TreeScene,
    };

    for (scene, source) in [
        (
            PythonScene::TomlStructure,
            include_str!("../../../fixtures/python-sample/pyproject.toml"),
        ),
        (
            PythonScene::YamlStructure,
            include_str!("../../../fixtures/python-sample/config/train.yaml"),
        ),
        (
            PythonScene::MarkdownStructure,
            include_str!("../../../fixtures/python-sample/README.md"),
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(scene.file());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, source).unwrap();
        for theme in [Appearance::Dark, Appearance::Light] {
            let mut work = Workbench::new(root.path(), cx);
            work.visual
                .update(|_, cx| cx.set_global(ThemeAdapter::new(theme)));
            work.update(|view, window, cx| {
                view.prepare_python_scene_driver();
                view.arrange_tree(TreeScene::Python(scene.file()), cx);
                view.arrange_python_scene(scene, window, cx);
            });
            work.until("the highlighted data format file", |work| {
                work.read(|view, cx| {
                    view.tree_scene_ready(cx) && view.web_document_ready(scene.file())
                })
            });
            work.update(|view, window, cx| view.arrange_python_scene(scene, window, cx));
            work.until("the data format Structure scene", |work| {
                work.read(|view, _| view.python_scene_ready(scene))
            });
            assert!(
                work.bounds("structure-list").is_some(),
                "{scene:?} {theme:?}"
            );
        }
    }
}

#[gpui::test]
fn the_status_menu_scenes_reach_idle_in_both_squall_themes(cx: &mut gpui::TestAppContext) {
    use crate::{
        state::{python_scenes::PythonScene, theme::Appearance, trust::FolderTrust},
        theme_adapter::ThemeAdapter,
        tree::TreeScene,
    };

    let root = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    for (scene, expected) in [
        (PythonScene::InterpreterPicker, "System"),
        (PythonScene::UvNotSynced, "uv sync"),
        (PythonScene::ServerMissing, "basedpyright"),
    ] {
        let path = root.path().join(scene.file());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            path,
            include_str!("../../../fixtures/python-sample/src/app/main.py"),
        )
        .unwrap();
        for theme in [Appearance::Dark, Appearance::Light] {
            let mut work = Workbench::new(root.path(), cx);
            work.update(|view, window, cx| {
                cx.set_global(ThemeAdapter::new(theme));
                view.folder_trust = Some(
                    FolderTrust::load(root.path().into(), support.path().into())
                        .persist()
                        .0,
                );
                view.prepare_python_scene_driver();
                view.arrange_tree(TreeScene::Python(scene.file()), cx);
                view.arrange_python_scene(scene, window, cx);
            });
            work.until("the Python status scene file did not open", |work| {
                work.read(|view, _| view.web_document_ready(scene.file()))
            });
            let mut ready = false;
            for _ in 0..100 {
                work.update(|view, window, cx| view.arrange_python_scene(scene, window, cx));
                work.settle();
                ready = work.read(|view, _| view.python_scene_ready(scene));
                if ready {
                    break;
                }
            }
            assert!(ready, "{scene:?} did not settle in {theme:?}");
            work.read(|view, _| {
                let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
                assert!(
                    rows.iter().any(|row| row.title().contains(expected)),
                    "{scene:?} in {theme:?} lacks {expected:?}: {:?}",
                    rows.iter().map(|row| row.title()).collect::<Vec<_>>()
                );
                assert!(
                    rows.iter()
                        .any(|row| row.title() == "Restart Python Language Servers" && !row.enabled),
                    "{scene:?} in {theme:?} should show the disabled Python restart row"
                );
                assert!(
                    rows.iter()
                        .all(|row| row.title() != "Restart Web Language Servers")
                );
            });
        }
    }
}
