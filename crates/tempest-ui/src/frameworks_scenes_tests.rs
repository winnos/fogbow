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
    let group = work.bounds("settings-frameworks-group").unwrap();
    let page = work.bounds("settings-frameworks").unwrap();
    assert!(postfix.bottom() <= group.top());
    assert!(group.bottom() <= page.top());
    if let Some(tools) = work.bounds("settings-tools-group") {
        assert!(page.bottom() <= tools.top());
    }
}
