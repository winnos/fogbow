use crate::{lsp::server_language, refactor_test_support::Workbench, state::web_scenes::WebScene};
use gpui::TestAppContext;
use std::path::Path;
use tempest_syntax::Token;

#[gpui::test]
fn web_scenes_open_highlighted_fixtures_without_the_typescript_server(cx: &mut TestAppContext) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/web-sample");
    let mut work = Workbench::new(&root, cx);
    work.update(|view, _, _| view.prepare_web_scene_driver());
    for (kind, file, expected) in [
        (WebScene::CssHighlight, "styles/app.css", Token::Property),
        (
            WebScene::ScssHighlight,
            "styles/theme.scss",
            Token::Variable,
        ),
        (
            WebScene::LessHighlight,
            "styles/legacy.less",
            Token::Variable,
        ),
        (WebScene::HtmlHighlight, "index.html", Token::Tag),
    ] {
        assert!(!work.read(|view, _| view.web_scene_ready(kind)));
        work.update(|view, window, cx| view.arrange_web_scene(kind, window, cx));
        work.settle();
        work.visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        work.until(file, |work| work.read(|view, _| view.web_scene_ready(kind)));
        work.read(|view, _| {
            let doc = view.documents.active().unwrap();
            assert!(doc.matches_file_path(&work.root.join(file)));
            assert!(doc.syntax.spans.iter().any(|span| span.token == expected));
            assert_eq!(server_language(doc), None);
        });
    }
}
