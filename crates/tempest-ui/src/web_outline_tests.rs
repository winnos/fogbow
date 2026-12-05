use crate::{
    refactor_test_support::Workbench,
    state::{dock::ToolWindowId, theme::Appearance, web_scenes::WebScene},
    theme_adapter::ThemeAdapter,
};
use gpui::TestAppContext;
use std::{path::Path, time::Duration};
use tempest_text::{EditCommand, EditKind};

#[gpui::test]
fn local_outline_refreshes_and_powers_the_structure_and_breadcrumbs(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    work.update(|view, _, _| view.prepare_web_scene_driver());
    let path = work.write(
        "main.html",
        "<main id='home'><p class='intro'>Hello</p></main>",
    );
    work.open(&path);
    work.update(|view, _, cx| view.select_at(33, false, false, cx));
    work.keys("cmd-7");
    work.until("HTML outline and breadcrumbs", |work| {
        work.read(|view, _| {
            view.lsp_session.is_none()
                && view.structure_presentation_ready()
                && view.breadcrumb_path_ready("p.intro")
        })
    });
    assert!(work.bounds("structure-list").is_some());

    let replace = |work: &mut Workbench, from: &str, to: &str| {
        work.update(|view, window, cx| {
            view.focus_editor(window, cx);
            let source = view
                .documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .to_string();
            let start = source.find(from).unwrap();
            view.select_at(start, false, false, cx);
            view.select_at(start + from.len(), true, false, cx);
            view.edit(EditCommand::Insert(to), EditKind::Isolated, cx);
        });
    };
    replace(&mut work, "intro", "body");
    work.settle();
    work.visual
        .executor()
        .advance_clock(Duration::from_millis(350));
    work.until("outline after edit", |work| {
        work.read(|view, _| {
            view.active_outline()
                .1
                .is_some_and(|outline| outline.data.nodes.iter().any(|node| node.name == "p.body"))
        })
    });

    work.update(|view, _, cx| view.set_power_save(true, cx));
    replace(&mut work, "body", "lead");
    work.settle();
    work.visual
        .executor()
        .advance_clock(Duration::from_millis(350));
    work.settle();
    work.read(|view, _| {
        let outline = view.active_outline().1.unwrap();
        assert!(outline.version < view.documents.active().unwrap().version);
        assert_eq!(outline.data.nodes[1].name, "p.body");
    });
    work.update(|view, _, cx| view.set_power_save(false, cx));
    work.settle();
    work.visual
        .executor()
        .advance_clock(Duration::from_millis(350));
    work.until("outline after Power Save", |work| {
        work.read(|view, _| {
            view.active_outline()
                .1
                .is_some_and(|outline| outline.data.nodes.iter().any(|node| node.name == "p.lead"))
        })
    });
}

#[gpui::test]
fn the_twenty_thousand_rule_fixture_uses_the_visible_list(cx: &mut TestAppContext) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/web-sample");
    let path = root
        .join("perf/large.css")
        .canonicalize()
        .expect("Run fixtures/web-sample/prepare.sh first");
    let mut work = Workbench::new(&root, cx);
    work.update(|view, _, _| view.prepare_web_scene_driver());
    work.open(&path);
    crate::structure_window::ROWS_RENDERED.set(0);
    work.keys("cmd-7");
    work.until("the full CSS outline", |work| {
        work.read(|view, _| {
            view.structure_presentation_ready() && view.structure.model.visible().len() == 20_000
        })
    });
    let painted = crate::structure_window::ROWS_RENDERED.get();
    assert!((1..200).contains(&painted), "{painted} rows were built");
    assert!(work.bounds("structure-list").is_some());
    assert!(work.bounds("structure-row-19999").is_none());
}

#[gpui::test]
fn w2_scenes_paint_structure_and_the_shared_chooser_in_both_themes(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/web-sample");
    for theme in [Appearance::Dark, Appearance::Light] {
        for (scene, selector) in [
            (WebScene::CssStructure, "structure-list"),
            (WebScene::HtmlStructure, "structure-list"),
            (WebScene::CssDefinitionChooser, "picker-row-0"),
        ] {
            let mut work = Workbench::new(&root, cx);
            work.visual
                .update(|_, cx| cx.set_global(ThemeAdapter::new(theme)));
            work.update(|view, _, _| view.prepare_web_scene_driver());
            work.update(|view, window, cx| view.arrange_web_scene(scene, window, cx));
            work.until("document ready before arranging the scene", |work| {
                work.read(|view, _| view.web_document_ready(scene.file()))
            });
            work.update(|view, window, cx| view.arrange_web_scene(scene, window, cx));
            work.until(&format!("W2 scene {scene:?} in {theme:?} ready"), |work| {
                work.read(|view, _| view.web_scene_ready(scene))
            });
            assert!(work.bounds(selector).is_some(), "{scene:?} {theme:?}");
            work.read(|view, _| {
                if scene == WebScene::CssDefinitionChooser {
                    let symbols = view.popup.as_ref().unwrap().symbols.as_ref().unwrap();
                    assert!(
                        symbols
                            .rows
                            .iter()
                            .all(|row| row.name.starts_with("styles/"))
                    );
                } else {
                    assert!(view.dock.showing(ToolWindowId::Structure));
                }
            });
        }
    }
}

#[gpui::test]
fn rust_outline_powers_structure_and_breadcrumbs_with_power_save(cx: &mut TestAppContext) {
    use crate::state::outline::Status;

    let temp = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    let source = "mod tools { impl Tool { fn run(&self) { let value = 1; } } }\n";
    let path = work.write("lib.rs", source);
    work.update(|view, _, cx| view.set_power_save(true, cx));
    let doc = work.open(&path);
    work.update(|view, _, cx| view.select_at(source.find("value").unwrap(), false, false, cx));
    work.until("Rust breadcrumbs without a server", |work| {
        work.read(|view, _| view.breadcrumb_path_ready("run"))
    });

    work.keys("cmd-7");
    work.until("Rust Structure is ready", |work| {
        work.read(|view, _| view.structure_presentation_ready())
    });
    assert!(work.bounds("structure-list").is_some());
    work.read(|view, _| {
        assert!(view.lsp_session.is_none());
        let (status, outline) = view.active_outline();
        assert_eq!(status, Status::Ready);
        let outline = outline.unwrap();
        let crumbs: Vec<_> = view
            .breadcrumb_symbol_nodes(outline)
            .iter()
            .map(|&index| outline.data.nodes[index as usize].name.as_str())
            .collect();
        assert_eq!(crumbs, ["tools", "impl Tool", "run"]);
    });

    work.update(|view, window, cx| {
        view.focus_editor(window, cx);
        let start = source.find("run").unwrap();
        view.select_at(start, false, false, cx);
        view.select_at(start + "run".len(), true, false, cx);
        view.edit(EditCommand::Insert("execute"), EditKind::Isolated, cx);
    });
    work.settle();
    work.visual
        .executor()
        .advance_clock(Duration::from_millis(350));
    work.settle();
    work.read(|view, _| {
        let outline = view.active_outline().1.unwrap();
        assert!(outline.version < view.documents.active().unwrap().version);
        assert_eq!(outline.data.nodes[2].name, "run");
    });

    work.update(|view, _, cx| view.save_document(doc, cx));
    work.until("Rust file saved", |work| {
        work.read(|view, _| !view.documents.active().unwrap().dirty)
    });
    work.visual
        .executor()
        .advance_clock(Duration::from_millis(350));
    work.until("Rust outline refreshed on save", |work| {
        work.read(|view, _| {
            view.active_outline().1.is_some_and(|outline| {
                outline.version == view.documents.active().unwrap().version
                    && outline.data.nodes[2].name == "execute"
            })
        })
    });
}
