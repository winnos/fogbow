use crate::{
    actions,
    refactor_test_support::Workbench,
    state::{
        scenes::{self, Step},
        settings_dialog::Page,
    },
};
use gpui::TestAppContext;

#[gpui::test]
fn the_scaffold_sets_the_seeded_flag(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.update(|view, _, _| {
        assert!(!view.web_lsp.seeded_features);
        view.prepare_frameworks_scene_driver();
        assert!(view.web_lsp.seeded_features);
        assert!(view.lsp_shutdown_started);
    });
}

#[test]
fn every_fw_scene_uses_the_project_tree_and_the_driver_hook() {
    for name in scenes::names()
        .into_iter()
        .filter(|name| name.starts_with("fw-"))
    {
        let scene = scenes::find(name).unwrap();
        assert!(scene.tree_required, "{name}");
        assert!(
            matches!(
                scene.steps,
                [Step::ShowShell, Step::MainTree, Step::Frameworks(_)]
            ),
            "{name}"
        );
    }
}

#[gpui::test]
fn frameworks_settings_opens_after_the_existing_completion_group(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.visual.dispatch_action(actions::FrameworksSettings);
    work.settle();
    assert!(work.bounds("settings-frameworks-page").is_some());
    work.read(|view, _| {
        assert_eq!(
            view.settings_dialog.as_ref().unwrap().page,
            Page::Frameworks
        );
    });
    let postfix = work.bounds("settings-postfix-templates").unwrap();
    let code_vision = work.bounds("settings-code-vision").unwrap();
    let page = work.bounds("settings-frameworks").unwrap();
    assert!(work.bounds("settings-frameworks-group").is_none());
    assert!(postfix.bottom() <= code_vision.top());
    assert_eq!(code_vision.bottom(), page.top());
    let tools = work.bounds("settings-tools-group").unwrap();
    assert_eq!(page.bottom(), tools.top());
}

#[gpui::test]
fn spans_shift_while_composing_in_a_script_block(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    use tempest_syntax::Token;

    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let source = "<script setup lang='ts'>\n// comment\nconst count: number = 1;\n</script>";
    let path = work.write("Comp.vue", source);
    work.open(&path);
    work.until("Vue syntax did not settle", |work| {
        work.read(|view, _| {
            view.active_syntax_ready()
                && view
                    .documents
                    .active()
                    .unwrap()
                    .syntax
                    .spans
                    .iter()
                    .any(|span| {
                        span.token == Token::Keyword
                            && span.range.start == source.find("const").unwrap()
                    })
        })
    });
    let original = source.find("const").unwrap();
    let marked = "tiếng ";
    work.update(|view, window, cx| {
        view.select_at(source.find("comment").unwrap(), false, false, cx);
        view.replace_and_mark_text_in_range(None, marked, None, window, cx);
        let (buffer, _) = view.visible_snapshot().unwrap();
        assert_eq!(
            buffer.to_string().find("const"),
            Some(original + marked.len())
        );
        assert_eq!(
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .to_string(),
            source
        );
        let (_, _, preview) = view.editor_snapshot().unwrap();
        let mut spans = view
            .documents
            .active()
            .unwrap()
            .syntax
            .spans
            .as_ref()
            .clone();
        tempest_syntax::shift_spans(&mut spans, &preview.unwrap());
        assert!(spans.iter().any(
            |span| span.token == Token::Keyword && span.range.start == original + marked.len()
        ));
        view.commit_composition();
        assert!(
            view.documents
                .active()
                .unwrap()
                .syntax
                .spans
                .iter()
                .any(|span| span.token == Token::Keyword
                    && span.range.start == original + marked.len())
        );
    });
}
