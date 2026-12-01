use crate::{
    state::actions::ActionId,
    web_completion_tests::{messages, open, with_web_servers},
};
use gpui::TestAppContext;
use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt, path::Path};
use tempest_text::{EditCommand, EditKind};

const WHOLE: &str = "textDocument/formatting";
const RANGE: &str = "textDocument/rangeFormatting";

fn response(root: &Path, start: usize, end: usize, text: &str) {
    fs::write(root.join("web-format-edits.json"), json!([{
        "range": {"start": {"line": 0, "character": start}, "end": {"line": 0, "character": end}},
        "newText": text,
    }]).to_string()).unwrap();
}

#[gpui::test]
fn css_and_html_manual_format_use_the_server_and_keep_one_undo_step(cx: &mut TestAppContext) {
    with_web_servers(
        cx,
        |_| {},
        |work, _| {
            let css = open(work, "style.css", "a{color:red}\n");
            response(&work.root, 1, 12, " { color: red; }");
            work.keys("alt-cmd-l");
            work.until("CSS formatted", |work| {
                work.text(css) == "a { color: red; }\n"
            });
            work.keys("cmd-z");
            assert_eq!(work.text(css), "a{color:red}\n");

            let html = open(work, "index.html", "<p>   hello</p>\n");
            work.update(|view, _, cx| {
                view.select_at(3, false, false, cx);
                view.select_at(6, true, false, cx);
            });
            response(&work.root, 3, 6, "");
            work.keys("alt-cmd-l");
            work.until("HTML selection formatted", |work| {
                work.text(html) == "<p>hello</p>\n"
            });
            work.keys("cmd-z");
            assert_eq!(work.text(html), "<p>   hello</p>\n");
            let whole = messages(&work.root, WHOLE);
            let range = messages(&work.root, RANGE);
            assert_eq!(whole.len(), 1);
            assert!(
                whole[0]["params"]["textDocument"]["uri"]
                    .as_str()
                    .unwrap()
                    .ends_with("style.css")
            );
            assert_eq!(range[0]["params"]["range"]["start"]["character"], 3);
            assert_eq!(range[0]["params"]["range"]["end"]["character"], 6);
            assert!(
                range[0]["params"]["textDocument"]["uri"]
                    .as_str()
                    .unwrap()
                    .ends_with("index.html")
            );
        },
    );
}

#[gpui::test]
fn declared_prettier_formats_web_files_before_the_server(cx: &mut TestAppContext) {
    with_web_servers(
        cx,
        |root| {
            fs::write(
                root.join("package.json"),
                r#"{"devDependencies":{"prettier":"3.9.0"}}"#,
            )
            .unwrap();
            let prettier = root.join("node_modules/.bin/prettier");
            fs::write(
                &prettier,
                "#!/bin/sh\n/bin/cat >/dev/null\nprintf 'a { color: blue; }\\n'\n",
            )
            .unwrap();
            fs::set_permissions(&prettier, fs::Permissions::from_mode(0o755)).unwrap();
        },
        |work, _| {
            let id = open(work, "style.css", "a{color:red}\n");
            response(&work.root, 1, 12, " { color: red; }");
            work.keys("alt-cmd-l");
            work.until("Prettier formatted the stylesheet", |work| {
                work.text(id) == "a { color: blue; }\n"
            });
            assert!(messages(&work.root, WHOLE).is_empty());
            work.keys("cmd-z");
            assert_eq!(work.text(id), "a{color:red}\n");
        },
    );
}

#[gpui::test]
fn no_web_formatter_disables_the_action(cx: &mut TestAppContext) {
    with_web_servers(
        cx,
        |root| fs::write(root.join("no-web-formatter"), "").unwrap(),
        |work, _| {
            open(work, "style.css", "a{color:red}\n");
            assert!(!work.read(|view, _| {
                ActionId::ReformatCode
                    .spec()
                    .enabled(&view.action_context(), true)
            }));
        },
    );
}

#[gpui::test]
fn stylesheet_save_formats_only_with_the_separate_web_setting(cx: &mut TestAppContext) {
    with_web_servers(
        cx,
        |_| {},
        |work, _| {
            let id = open(work, "style.css", "a{color:red}\n");
            let path = work.root.join("style.css");
            response(&work.root, 0, 12, "a { color: red; }");
            work.update(|view, _, cx| {
                view.settings.actions_on_save_reformat = true;
                assert!(!view.settings.actions_on_save_reformat_web);
                view.select_at("a{color:red}\n".len(), false, false, cx);
                view.edit(EditCommand::Insert("/* saved */\n"), EditKind::Isolated, cx);
            });
            work.keys("cmd-s");
            work.until("ordinary CSS save", |_| {
                fs::read_to_string(&path).unwrap() == "a{color:red}\n/* saved */\n"
            });
            assert!(messages(&work.root, WHOLE).is_empty());

            work.update(|view, _, _| {
                view.settings.actions_on_save_reformat = false;
                view.settings.actions_on_save_reformat_web = true;
            });
            work.update(|view, _, cx| view.save_document(id, cx));
            work.until("opted-in CSS save", |_| {
                fs::read_to_string(&path).unwrap() == "a { color: red; }\n/* saved */\n"
            });
            assert_eq!(messages(&work.root, WHOLE).len(), 1);
        },
    );
}
