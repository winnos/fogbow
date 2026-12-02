use crate::web_completion_tests::{messages, open, until_frame, with_web_servers};
use gpui::TestAppContext;
use std::fs;
use tempest_text::{EditCommand, EditKind};

#[gpui::test]
fn web_hover_renders_primary_markup_and_discards_a_stale_version(cx: &mut TestAppContext) {
    with_web_servers(
        cx,
        |_| {},
        |work, _| {
            for (file, source, caret, language) in [
                ("style.css", "a { color: red }\n", 6, "css"),
                ("index.html", "<p>hello</p>\n", 1, "html"),
            ] {
                open(work, file, source);
                work.update(|view, _, cx| {
                    view.select_at(caret, false, false, cx);
                    assert!(view.show_hover(cx));
                });
                until_frame(work, "hover markup", |work| {
                    work.read(|view, _| view.arrange_hover_scene_ready(false))
                });
                assert!(work.bounds("hover-documentation").is_some());
                work.read(|view, _| {
                    let documentation = view.hover_documentation.documentation.as_ref().unwrap();
                    assert!(
                        format!("{:?}", documentation.model.blocks)
                            .contains(&format!("{language} hover"))
                    );
                });
            }
            let hold = work.root.join("hold-web-hover");
            fs::write(&hold, "").unwrap();
            work.update(|view, _, cx| assert!(view.show_hover(cx)));
            work.until("stale hover reached server", |work| {
                messages(&work.root, "textDocument/hover").len() == 3
            });
            work.update(|view, _, cx| view.edit(EditCommand::Insert("x"), EditKind::Isolated, cx));
            fs::remove_file(hold).unwrap();
            until_frame(work, "server received the newer version", |work| {
                work.read(|view, _| view.web_lsp_settled())
            });
            assert!(work.bounds("hover-documentation").is_none());
            assert!(work.read(|view, _| view.hover_documentation.documentation.is_none()));
        },
    );
}
