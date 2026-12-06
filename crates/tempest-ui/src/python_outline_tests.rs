use crate::{
    refactor_test_support::Workbench,
    state::{dock::ToolWindowId, trust::FolderTrust},
};
use gpui::TestAppContext;
use std::time::Duration;
use tempest_text::{EditCommand, EditKind};

const SOURCE: &str = "COUNT = 1\nclass Model:\n    def fit(self):\n        return COUNT\n";

fn outline_workbench(cx: &mut TestAppContext) -> (tempfile::TempDir, Workbench) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let canonical = work.root.clone();
    work.update(|view, _, _| {
        view.prepare_python_scene_driver();
        let mut trust = FolderTrust::load(canonical.clone(), canonical.join("trust"));
        trust.dont_trust();
        view.folder_trust = Some(trust);
    });
    let path = work.write("models.py", SOURCE);
    work.open(&path);
    work.update(|view, window, cx| view.show_tool_window(ToolWindowId::Structure, window, cx));
    work.until("the local Python Structure view", |work| {
        work.read(|view, _| view.structure_presentation_ready())
    });
    (root, work)
}

fn rename_method(work: &mut Workbench) {
    let start = SOURCE.find("fit").unwrap();
    work.update(|view, window, cx| {
        view.focus_editor(window, cx);
        view.select_at(start, false, false, cx);
        view.select_at(start + "fit".len(), true, false, cx);
        view.edit(EditCommand::Insert("train"), EditKind::Isolated, cx);
    });
    work.settle();
    work.visual
        .executor()
        .advance_clock(Duration::from_millis(350));
    work.settle();
}

#[gpui::test]
fn the_outline_is_ready_in_an_untrusted_folder(cx: &mut TestAppContext) {
    let (_root, mut work) = outline_workbench(cx);
    work.read(|view, _| {
        assert_eq!(view.server_trust(), Some(false));
        assert!(view.lsp_session.is_none());
        let outline = &view.active_outline().1.unwrap().data;
        assert_eq!(
            outline
                .nodes
                .iter()
                .map(|node| node.name.as_str())
                .collect::<Vec<_>>(),
            ["COUNT", "Model", "fit"]
        );
        assert_eq!(outline.parent, [None, None, Some(1)]);
    });
    assert!(work.bounds("structure-list").is_some());
}

#[gpui::test]
fn structure_and_breadcrumbs_update_after_an_edit(cx: &mut TestAppContext) {
    let (_root, mut work) = outline_workbench(cx);
    rename_method(&mut work);
    work.until("the renamed method in Structure and breadcrumbs", |work| {
        work.read(|view, _| {
            let tree = view.structure.model.visible();
            view.structure_presentation_ready()
                && tree.rows().iter().any(|row| {
                    tree.get(&row.key)
                        .is_some_and(|symbol| symbol.name == "train")
                })
                && view.breadcrumb_path_ready("train")
        })
    });
    assert!(work.bounds("breadcrumb-train").is_some());
}

#[gpui::test]
fn no_update_on_edit_under_power_save(cx: &mut TestAppContext) {
    let (_root, mut work) = outline_workbench(cx);
    work.update(|view, _, cx| view.set_power_save(true, cx));
    rename_method(&mut work);
    work.read(|view, _| {
        let outline = view.active_outline().1.unwrap();
        assert!(outline.version < view.documents.active().unwrap().version);
        assert_eq!(outline.data.nodes[2].name, "fit");
    });
}

#[gpui::test]
fn selecting_a_row_moves_the_caret_to_the_definition(cx: &mut TestAppContext) {
    let (_root, mut work) = outline_workbench(cx);
    work.click("structure-row-1");
    work.read(|view, _| {
        assert_eq!(
            view.documents.active().unwrap().selections.selections[0].head,
            SOURCE.find("Model").unwrap()
        );
    });
}

#[gpui::test]
fn breadcrumbs_follow_the_caret_into_a_method(cx: &mut TestAppContext) {
    let (_root, mut work) = outline_workbench(cx);
    let caret = SOURCE.find("return").unwrap();
    work.update(|view, _, cx| view.select_at(caret, false, false, cx));
    work.until("Model › fit breadcrumbs", |work| {
        work.read(|view, _| view.breadcrumbs_visible() && view.breadcrumb_path_ready("fit"))
    });
    work.read(|view, _| {
        assert_eq!(
            view.active_outline().1.unwrap().data.crumb_text(caret),
            "Model › fit"
        );
    });
}

#[gpui::test]
fn a_large_python_outline_only_paints_visible_rows(cx: &mut TestAppContext) {
    use crate::structure_window::ROWS_RENDERED;

    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.update(|view, _, _| view.prepare_python_scene_driver());
    let path = work.write("large.py", &"VALUE = 1\n".repeat(10_000));
    work.open(&path);
    ROWS_RENDERED.set(0);
    work.update(|view, window, cx| view.show_tool_window(ToolWindowId::Structure, window, cx));
    work.until("the virtualized Python outline", |work| {
        work.read(|view, _| {
            view.structure_presentation_ready() && view.structure.model.visible().len() == 10_000
        })
    });
    let painted = ROWS_RENDERED.get();
    assert!((1..200).contains(&painted), "{painted} rows painted");
    assert!(work.bounds("structure-list").is_some());
    assert!(work.bounds("structure-row-9999").is_none());
}

#[gpui::test]
fn toml_yaml_and_markdown_have_an_outline_and_breadcrumbs(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.update(|view, _, _| view.prepare_python_scene_driver());
    for (file, source, needle, expected) in [
        (
            "sample.toml",
            "[project]\nname = 'sample'\n",
            "name",
            "[project] › name",
        ),
        (
            "sample.yaml",
            "training:\n  dataset:\n    shuffle: true\n",
            "shuffle",
            "training › dataset › shuffle",
        ),
        (
            "sample.md",
            "# Sample\n\n## Usage\n\nOpen the project.\n",
            "Usage",
            "Sample › Usage",
        ),
    ] {
        let path = work.write(file, source);
        work.open(&path);
        let caret = source.find(needle).unwrap();
        work.update(|view, window, cx| {
            view.select_at(caret, false, false, cx);
            view.show_tool_window(ToolWindowId::Structure, window, cx);
        });
        work.until("the data format Structure and breadcrumbs", |work| {
            work.read(|view, _| {
                view.structure_presentation_ready()
                    && view.breadcrumbs_visible()
                    && view.breadcrumb_path_ready(needle)
            })
        });
        assert!(work.bounds("structure-list").is_some());
        work.read(|view, _| {
            assert_eq!(
                view.active_outline().1.unwrap().data.crumb_text(caret),
                expected
            );
        });
    }
}

#[gpui::test]
fn toml_yaml_and_markdown_without_symbols_show_the_empty_state(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.update(|view, _, _| view.prepare_python_scene_driver());
    for (file, source) in [
        ("empty.toml", "# no tables or keys\n"),
        ("empty.yaml", "# no keys\n"),
        (
            "prose.md",
            "Plain prose without any heading.\n\nA second paragraph.\n",
        ),
        ("blank.md", ""),
    ] {
        let path = work.write(file, source);
        work.open(&path);
        work.update(|view, window, cx| view.show_tool_window(ToolWindowId::Structure, window, cx));
        work.until("the empty data format Structure", |work| {
            work.read(|view, _| view.structure_presentation_ready())
        });
        work.read(|view, _| {
            assert!(
                view.active_outline().1.unwrap().data.nodes.is_empty(),
                "{file} produced symbols"
            );
        });
        assert!(
            work.bounds("structure-status-No structure for this file")
                .is_some(),
            "{file} has no empty-state message"
        );
        assert!(
            work.bounds("structure-list").is_none(),
            "{file} painted an empty list"
        );
    }
}
