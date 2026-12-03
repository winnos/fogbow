use crate::{
    refactor_test_support::Workbench,
    state::{dock::ToolWindowId, lsp::SymbolNode, outline::OutlineData},
};
use gpui::TestAppContext;
use std::{path::Path, time::Duration};
use tempest_text::{EditCommand, EditKind};

const VUE: &str = include_str!("../../../fixtures/vue-sample/src/App.vue");

fn sample() -> OutlineData {
    super::build(Path::new("App.vue"), VUE)
}

fn names(outline: &OutlineData, depth: u16) -> Vec<&str> {
    outline
        .nodes
        .iter()
        .filter(|node| node.depth == depth)
        .map(|node| node.name.as_str())
        .collect()
}

#[test]
fn vue_blocks_are_roots_in_document_order() {
    let outline = sample();
    assert_eq!(
        names(&outline, 0),
        ["template", "script setup (ts)", "style scoped (scss)"]
    );
    let custom = super::build(
        Path::new("Custom.vue"),
        "<i18n>words</i18n><script>let a=1</script><style module lang='less'>.a{}</style>",
    );
    assert_eq!(
        names(&custom, 0),
        ["i18n", "script (js)", "style module (less)"]
    );
}

#[test]
fn style_root_lists_scss_rules() {
    let outline = sample();
    let style = outline
        .nodes
        .iter()
        .position(|row| row.name == "style scoped (scss)")
        .unwrap();
    assert!(
        outline.nodes[style + 1..]
            .iter()
            .any(|row| row.depth == 1 && row.name == ".welcome")
    );
    assert!(
        outline.nodes[style + 1..]
            .iter()
            .any(|row| row.depth == 2 && row.name == "button")
    );
}

#[test]
fn script_root_lists_top_level_declarations() {
    let outline = sample();
    let script = outline
        .nodes
        .iter()
        .position(|row| row.name == "script setup (ts)")
        .unwrap();
    let declarations: Vec<_> = outline.nodes[script + 1..]
        .iter()
        .take_while(|row| row.depth > 0)
        .map(|row| row.name.as_str())
        .collect();
    assert_eq!(declarations, ["title", "name", "count"]);
}

#[test]
fn template_root_lists_the_element_tree() {
    let outline = sample();
    assert_eq!(outline.nodes[1].name, "main.welcome");
    assert_eq!(outline.nodes[1].depth, 1);
    assert_eq!(outline.nodes[2].name, "h1");
    assert_eq!(outline.nodes[2].depth, 2);
}

#[test]
fn svelte_file_has_markup_and_script_roots() {
    let outline = super::build(
        Path::new("Counter.svelte"),
        "<script module>let global = 1</script>\n<script lang='ts'>let count = 0</script>\n<h1>{count}</h1>\n<style>h1 { color: red }</style>",
    );
    assert_eq!(
        names(&outline, 0),
        ["script module", "script", "markup", "style"]
    );
    assert_eq!(names(&outline, 1), ["global", "count", "h1", "h1"]);
}

fn open_structure(root: &Path, cx: &mut TestAppContext) -> Workbench {
    let mut work = Workbench::new(root, cx);
    work.update(|view, _, cx| view.begin_folder_trust(root.join("support"), cx));
    work.until("folder trust prompt", |work| {
        work.read(|view, _| view.trust_dialog_visible())
    });
    work.update(|view, _, cx| view.answer_folder_trust(false, cx));
    let path = work.write("App.vue", VUE);
    work.open(&path);
    work.update(|view, window, cx| view.toggle_tool_window(ToolWindowId::Structure, window, cx));
    work.until("SFC Structure rows", |work| {
        work.read(|view, _| view.structure_presentation_ready())
    });
    work
}

#[gpui::test]
fn the_outline_is_ready_in_an_untrusted_folder(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = open_structure(root.path(), cx);
    work.read(|view, _| {
        assert_eq!(view.server_trust(), Some(false));
        assert_eq!(
            names(&view.active_outline().1.unwrap().data, 0),
            ["template", "script setup (ts)", "style scoped (scss)"]
        );
    });
    assert!(work.bounds("structure-list").is_some());
}

fn replace_class(work: &mut Workbench, name: &str) {
    work.update(|view, window, cx| {
        view.focus_editor(window, cx);
        let start = VUE.find("welcome").unwrap();
        view.select_at(start, false, false, cx);
        view.select_at(start + "welcome".len(), true, false, cx);
        view.edit(EditCommand::Insert(name), EditKind::Isolated, cx);
    });
    work.settle();
    work.visual
        .executor()
        .advance_clock(Duration::from_millis(350));
    work.settle();
}

fn node_exists(work: &Workbench, name: &str) -> bool {
    work.read(|view, _| {
        view.active_outline()
            .1
            .is_some_and(|outline| outline.data.nodes.iter().any(|node| node.name == name))
    })
}

#[gpui::test]
fn rows_update_after_an_edit(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = open_structure(root.path(), cx);
    replace_class(&mut work, "hello");
    work.until("edited template outline", |work| {
        node_exists(work, "main.hello")
    });
    assert!(!node_exists(&work, "main.welcome"));
}

#[gpui::test]
fn no_update_on_edit_under_power_save(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = open_structure(root.path(), cx);
    work.update(|view, _, cx| view.set_power_save(true, cx));
    replace_class(&mut work, "idle");
    assert!(node_exists(&work, "main.welcome"));
    assert!(!node_exists(&work, "main.idle"));
    work.read(|view, _| {
        assert!(
            view.active_outline().1.unwrap().version < view.documents.active().unwrap().version
        );
    });
}

#[gpui::test]
fn selecting_a_row_moves_the_caret_into_the_block(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = open_structure(root.path(), cx);
    work.update(|view, window, cx| {
        let outline = view.active_outline().1.unwrap();
        let tree = view.structure.model.visible();
        let key = tree
            .rows()
            .iter()
            .find(|visible| {
                tree.get(&visible.key)
                    .and_then(|row| row.node)
                    .and_then(|node| outline.data.nodes.get(node as usize))
                    .is_some_and(|row: &SymbolNode| row.name == "style scoped (scss)")
            })
            .unwrap()
            .key
            .clone();
        let stamp = view.structure_stamp().unwrap();
        assert!(view.select_structure_row(stamp, &key, window, cx));
    });
    work.keys("enter");
    work.read(|view, _| {
        assert_eq!(
            view.documents.active().unwrap().selections.selections[0].head,
            VUE.find("<style").unwrap() + 1
        );
    });
}
