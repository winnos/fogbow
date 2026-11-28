use crate::{foundation::Foundation, state::theme::Appearance, theme_adapter::ThemeAdapter};
use gpui::TestAppContext;
use tempest_syntax::Token;

fn init_theme(cx: &mut TestAppContext) {
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
        crate::theme_adapter::register_fonts(app);
    });
}

#[gpui::test]
fn a_yaml_eslintrc_stays_plain_text_and_a_json_one_is_highlighted(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let yaml = folder.path().join(".eslintrc");
    let json = folder.path().join("json/.eslintrc");
    std::fs::create_dir(json.parent().unwrap()).unwrap();
    std::fs::write(&yaml, "root: true\n").unwrap();
    std::fs::write(&json, "// config\n{\"root\": true,}\n").unwrap();
    init_theme(cx);
    let window = cx.add_window(|window, cx| Foundation::new(window, cx));
    let owner = window.root(cx).unwrap();
    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    for (path, highlighted) in [(yaml, false), (json, true)] {
        owner.update(&mut visual, |view, cx| view.open_document(path, cx));
        visual.run_until_parked();
        owner.read_with(&visual, |view, _| {
            let doc = view.documents.active().unwrap();
            assert!(view.active_syntax_ready());
            assert_eq!(doc.syntax.tree(doc.version).is_some(), highlighted);
            assert_eq!(
                doc.syntax
                    .spans
                    .iter()
                    .any(|span| span.token == Token::Comment),
                highlighted
            );
        });
    }
}

#[gpui::test]
fn fold_all_in_an_extensionless_yaml_config_schedules_no_retry(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join(".prettierrc");
    std::fs::write(&path, "semi: false\n").unwrap();
    init_theme(cx);
    let window = cx.add_window(|window, cx| {
        let mut view = Foundation::new(window, cx);
        view.open_document(path, cx);
        view
    });
    let owner = window.root(cx).unwrap();
    cx.run_until_parked();
    owner.read_with(cx, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.buffer.is_some());
        assert!(doc.syntax.tree(doc.version).is_none());
    });
    // Isolate timers scheduled by Fold All from those left by opening the window.
    cx.dispatcher.drain_tasks();
    owner.update(cx, |view, cx| view.fold_all(cx));
    cx.run_until_parked();
    assert!(
        !cx.dispatcher.advance_clock_to_next_timer(),
        "Fold All scheduled a retry for a buffer with no syntax tree"
    );
}

#[test]
fn tsconfig_and_vscode_files_use_the_jsonc_language() {
    for path in [
        "tsconfig.json",
        "src/tsconfig.app.json",
        ".vscode/settings.json",
    ] {
        let buffer = tempest_text::Buffer::new("// config\n{}");
        assert_eq!(
            crate::state::syntax::syntax_language(std::path::Path::new(path), Some(&buffer))
                .map(|language| language.id),
            Some("jsonc"),
            "{path}",
        );
    }
}
