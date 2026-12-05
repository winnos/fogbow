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
