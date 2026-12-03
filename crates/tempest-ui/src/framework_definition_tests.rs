use crate::{
    framework_lsp::framework_lsp_tests::wait,
    vue_bridge::vue_bridge_tests::{ready, select, traffic, workbench},
};
use gpui::TestAppContext;

#[gpui::test]
fn definition_in_a_vue_script_goes_to_typescript_only(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    let id = work.open("App.vue", cx);
    ready(&work, id, cx);
    select(&work, "const title", cx);
    work.owner
        .update(cx, |view, cx| assert!(view.go_to_definition(cx)));
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.documents
                .active()
                .is_some_and(|doc| doc.name() == "server-target.ts")
        })
    });
    assert!(
        traffic(&work, "typescript-language-server")
            .iter()
            .any(|frame| frame["method"] == "textDocument/definition")
    );
    assert!(
        !traffic(&work, "vue-language-server")
            .iter()
            .any(|frame| frame["method"] == "textDocument/definition")
    );
    cx.quit();
}

#[gpui::test]
fn definition_in_a_vue_template_goes_to_vue(cx: &mut TestAppContext) {
    let work = workbench(cx, true, true);
    let id = work.open("App.vue", cx);
    ready(&work, id, cx);
    select(&work, "<HelloCard", cx);
    work.owner
        .update(cx, |view, cx| assert!(view.go_to_definition(cx)));
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.documents
                .active()
                .is_some_and(|doc| doc.name() == "server-target.ts")
        })
    });
    assert!(
        traffic(&work, "vue-language-server")
            .iter()
            .any(|frame| frame["method"] == "textDocument/definition")
    );
    assert!(
        !traffic(&work, "typescript-language-server")
            .iter()
            .any(|frame| frame["method"] == "textDocument/definition")
    );
    cx.quit();
}

#[gpui::test]
fn framework_definition_chooser_labels_are_relative_under_a_symlinked_root(
    cx: &mut TestAppContext,
) {
    let work = workbench(cx, true, true);
    let id = work.open("App.vue", cx);
    ready(&work, id, cx);
    let alias = work.fixture.temp.path().join("project-alias");
    std::os::unix::fs::symlink(&work.fixture.root, &alias).unwrap();
    std::fs::write(work.fixture.root.join("multiple-framework-definitions"), "").unwrap();
    std::fs::write(work.fixture.root.join("server-other.ts"), "export {};").unwrap();
    select(&work, "<HelloCard", cx);
    work.owner.update(cx, |view, cx| {
        view.project_root = Some(alias);
        assert!(view.go_to_definition(cx));
    });
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.popup.as_ref().is_some_and(|popup| {
                popup
                    .symbols
                    .as_ref()
                    .is_some_and(|symbols| symbols.rows.len() == 2)
            })
        })
    });
    work.owner.read_with(cx, |view, _| {
        let symbols = view.popup.as_ref().unwrap().symbols.as_ref().unwrap();
        let labels: Vec<_> = symbols.rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(labels, ["server-target.ts:1", "server-other.ts:1"]);
    });
    cx.quit();
}
