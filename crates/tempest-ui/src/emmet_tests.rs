use gpui::{Entity, EntityInputHandler, TestAppContext, VisualTestContext};
use tempest_text::{Selection, SelectionSet};

use crate::{
    actions,
    foundation::Foundation,
    input::tests::{setup_document, state},
    state::{actions::ActionId, snippet::SnippetSession},
};

fn setup(
    cx: &mut TestAppContext,
    path: &str,
    marked: &str,
) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    let caret = marked.find('|').unwrap();
    let (root, owner, mut visual) =
        setup_document(cx, path, marked.replacen('|', "", 1).as_bytes());
    owner.update(&mut visual, |view, cx| {
        view.select_at(caret, false, false, cx)
    });
    visual.run_until_parked();
    (root, owner, visual)
}

fn assert_editor(owner: &Entity<Foundation>, visual: &VisualTestContext, marked: &str) {
    let caret = marked.find('|').unwrap();
    assert_eq!(
        state(owner, visual),
        (marked.replacen('|', "", 1), Selection::caret(caret))
    );
}

fn action(visual: &mut VisualTestContext) {
    visual.update(|window, cx| {
        window.dispatch_action(Box::new(actions::ExpandEmmetAbbreviation), cx)
    });
}

#[gpui::test]
fn html_expands_to_an_indented_snippet_with_one_undo_step(cx: &mut TestAppContext) {
    let original = "<main>\n  ul>li.item*3|\n</main>";
    let (_root, owner, mut visual) = setup(cx, "a.html", original);
    visual.simulate_keystrokes("tab");
    let expanded = "<main>\n  <ul>\n      <li class=\"item\">|</li>\n      <li class=\"item\"></li>\n      <li class=\"item\"></li>\n  </ul>\n</main>";
    assert_editor(&owner, &visual, expanded);
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.snippet.as_ref().unwrap().stops.len(), 4);
        assert_eq!(doc.version, 1);
    });
    visual.simulate_keystrokes("tab");
    let (text, selection) = state(&owner, &visual);
    assert_eq!(text, expanded.replace('|', ""));
    let second = text.match_indices("<li class=\"item\">").nth(1).unwrap().0;
    assert_eq!(selection.head, second + "<li class=\"item\">".len());
    visual.simulate_keystrokes("cmd-z");
    assert_editor(&owner, &visual, original);
}

#[gpui::test]
fn jsx_and_css_families_use_their_expansion_modes(cx: &mut TestAppContext) {
    for path in ["a.jsx", "a.tsx"] {
        let (_root, owner, mut visual) = setup(cx, path, "const App = () => (div.foo|);");
        visual.simulate_keystrokes("tab");
        assert_editor(
            &owner,
            &visual,
            "const App = () => (<div className=\"foo\">|</div>);",
        );
    }
    let (_root, owner, mut visual) = setup(cx, "a.tsx", "function App(){return(div.foo|);}");
    visual.simulate_keystrokes("tab");
    assert_editor(
        &owner,
        &visual,
        "function App(){return(<div className=\"foo\">|</div>);}",
    );
    let (_root, owner, mut visual) = setup(cx, "a.tsx", "div.foo|");
    visual.simulate_keystrokes("tab");
    assert_editor(&owner, &visual, "<div className=\"foo\">|</div>");
    for path in ["a.css", "a.scss", "a.less"] {
        let (_root, owner, mut visual) = setup(cx, path, ".card {\n  m10|\n}");
        visual.simulate_keystrokes("tab");
        assert_editor(&owner, &visual, ".card {\n  margin: 10px;|\n}");
    }
}

#[gpui::test]
fn blocked_abbreviations_tab_through_without_expanding(cx: &mut TestAppContext) {
    for (path, example) in [
        ("a.html", "<!-- div| -->"),
        ("a.html", "<div title=\"div|\" />"),
        ("a.css", ".rule { color: m10|; }"),
        ("a.css", ".rule { content: \"m10|\"; }"),
        ("a.css", ".rule { /* m10| */ }"),
        ("a.tsx", "React.PropTypes.object|"),
        ("a.tsx", "const n = data.length|"),
        ("a.tsx", "const n = title.trim|"),
        ("a.tsx", "const n = items.map|"),
        ("a.tsx", "const n = form.reset|"),
        ("a.tsx", "const n = p|"),
        ("a.tsx", "const n = \"div.foo|\";"),
        ("a.tsx", "// div.foo|"),
        ("a.tsx", "const App = () => (div.f|oo);"),
        ("a.tsx", "const div = 1; const App = () => (div.foo|);"),
    ] {
        let (_root, owner, mut visual) = setup(cx, path, example);
        visual.simulate_keystrokes("tab");
        let (text, caret) = state(&owner, &visual);
        let original = example.replace('|', "");
        let at = example.find('|').unwrap();
        assert!(caret.head > at, "{example}");
        assert!(
            text[at..caret.head].chars().all(char::is_whitespace),
            "{example}"
        );
        assert_eq!(
            format!("{}{}", &text[..at], &text[caret.head..]),
            original,
            "{example}"
        );
    }
}

#[gpui::test]
fn explicit_action_bypasses_jsx_guard_and_toggle_and_reports_errors(cx: &mut TestAppContext) {
    let (_root, owner, mut visual) = setup(cx, "a.tsx", "const App = () => (div.foo|);");
    owner.update(&mut visual, |view, _| view.settings.emmet_jsx = false);
    visual.simulate_keystrokes("tab");
    assert!(!state(&owner, &visual).0.contains("<div"));
    visual.simulate_keystrokes("cmd-z");
    action(&mut visual);
    assert_editor(
        &owner,
        &visual,
        "const App = () => (<div className=\"foo\">|</div>);",
    );

    let (_root, owner, mut visual) = setup(cx, "a.tsx", "Widget|");
    visual.simulate_keystrokes("cmd-shift-p");
    visual.simulate_input("Expand Emmet Abbreviation");
    visual.simulate_keystrokes("enter");
    visual.update(|window, app| window.simulate_next_frame(app));
    visual.run_until_parked();
    assert_editor(&owner, &visual, "<Widget>|</Widget>");

    let (_root, owner, mut visual) = setup(cx, "a.html", "div>>|");
    action(&mut visual);
    assert_editor(&owner, &visual, "div>>|");
    owner.read_with(&visual, |view, _| {
        let dialog = view.dialog.as_ref().unwrap();
        assert!(dialog.body.contains("unexpected character"));
    });

    let spec = ActionId::ExpandEmmetAbbreviation.spec();
    assert!(spec.palette_listable);
    assert!(spec.shortcut.is_none());
}

#[gpui::test]
fn master_switch_and_expansion_limit_leave_tab_to_indent(cx: &mut TestAppContext) {
    let (_root, owner, mut visual) = setup(cx, "a.html", "div|");
    owner.update(&mut visual, |view, _| view.settings.emmet_enabled = false);
    visual.simulate_keystrokes("tab");
    assert_eq!(state(&owner, &visual).0.trim_end(), "div");
    assert!(state(&owner, &visual).1.head > 3);
    owner.read_with(&visual, |view, _| {
        assert!(
            !ActionId::ExpandEmmetAbbreviation
                .spec()
                .enabled(&view.action_context(), true)
        );
    });

    let (_root, owner, mut visual) = setup(cx, "a.html", "div*5000|");
    visual.simulate_keystrokes("tab");
    assert!(state(&owner, &visual).0.trim_end() == "div*5000");
    owner.read_with(&visual, |view, _| assert!(view.dialog.is_none()));
}

#[gpui::test]
fn tab_while_composing_only_commits_the_mark(cx: &mut TestAppContext) {
    let (_root, owner, mut visual) = setup(cx, "a.html", "<p>|</p>");
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "div", None, window, cx);
        });
    });
    assert_editor(&owner, &visual, "<p>|</p>");
    owner.read_with(&visual, |view, _| assert!(view.composition().is_some()));
    visual.simulate_keystrokes("tab");
    assert_editor(&owner, &visual, "<p>div|</p>");
    owner.read_with(&visual, |view, _| {
        assert!(view.composition().is_none());
        assert!(view.documents.active().unwrap().snippet.is_none());
    });
    visual.simulate_keystrokes("tab");
    assert_editor(&owner, &visual, "<p><div>|</div></p>");
}

#[gpui::test]
fn completion_and_live_snippets_win_before_emmet(cx: &mut TestAppContext) {
    let (_root, owner, mut visual) = setup(cx, "a.html", "div|");
    visual.update(|window, app| {
        owner.update(app, |view, _| {
            view.web_lsp.seeded_features = true;
            let mut current = view.signature_current().unwrap();
            let (server, generation) = view
                .web_feature_identity(current.document.unwrap())
                .unwrap();
            current.session = server;
            current.generation = Some(generation);
            let doc = view.documents.get_mut(current.document.unwrap()).unwrap();
            let request = doc.completion.begin(&current, 0, 3, true);
            let answer = crate::web_completion::scene_answer(doc.version, &["divider"], 10);
            let list = crate::state::completion::List::prepare(
                doc.completion.next_list_id(),
                &request,
                answer,
            );
            assert!(
                doc.completion
                    .adopt(list, &current, doc.buffer.as_ref().unwrap(), 3, false)
            );
            let list = doc.completion.showing.as_mut().unwrap();
            assert!(list.apply_ranked(list.rank(|| false).unwrap()));
            assert_eq!(list.view.len(), 1);
        });
        window.dispatch_action(Box::new(actions::Indent), app);
    });
    assert_editor(&owner, &visual, "divider|");

    let (_root, owner, mut visual) = setup(cx, "a.html", "div| then");
    owner.update(&mut visual, |view, _| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.snippet = SnippetSession::start(vec![vec![3..3], vec![8..8]], &SelectionSet::caret(3));
        assert!(doc.snippet.is_some());
    });
    visual.simulate_keystrokes("tab");
    assert_editor(&owner, &visual, "div then|");
}

#[gpui::test]
fn emmet_runs_before_closer_skip(cx: &mut TestAppContext) {
    for (abbreviation, expected) in [
        ("div.foo", "(<div className=\"foo\">|</div>)"),
        ("unknown", "(unknown)|"),
    ] {
        let (_root, owner, mut visual) = setup(cx, "a.tsx", "|");
        visual.simulate_input("(");
        visual.simulate_input(abbreviation);
        visual.simulate_keystrokes("tab");
        assert_editor(&owner, &visual, expected);
    }
}

#[gpui::test]
fn emmet_snippet_owns_edits_to_its_tag_names(cx: &mut TestAppContext) {
    let (_root, owner, mut visual) = setup(cx, "a.html", "ul>li*2|");
    visual.simulate_keystrokes("tab");
    owner.read_with(&visual, |view, _| {
        assert!(view.documents.active().unwrap().snippet.is_some())
    });
    let name = state(&owner, &visual).0.find("<li>").unwrap() + 1;
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_text_in_range(Some(name..name + 2), "lix", window, cx)
        })
    });
    let (source, _) = state(&owner, &visual);
    assert!(source.contains("<lix></li>"), "{source}");
    owner.read_with(&visual, |view, _| {
        assert!(view.documents.active().unwrap().tag_mirror().is_none());
    });
}

#[gpui::test]
fn web_languages_checkboxes_persist_independent_emmet_settings(cx: &mut TestAppContext) {
    use crate::{refactor_test_support::Workbench, state::settings_dialog::Page};

    let root = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.update(|view, window, cx| {
        view.config_directory = Some(config.path().to_owned());
        view.open_settings_dialog(Page::WebLanguages, window, cx);
    });
    work.settle();
    work.update(|view, _, cx| {
        view.web_lsp.settings_scroll.scroll_to_bottom();
        cx.notify();
    });
    work.settle();
    work.click("settings-emmet-jsx");
    work.read(|view, _| assert!(view.settings.emmet_enabled && !view.settings.emmet_jsx));
    work.click("settings-emmet-enabled");
    work.read(|view, _| assert!(!view.settings.emmet_enabled && !view.settings.emmet_jsx));
    let saved = std::fs::read_to_string(config.path().join("settings.json")).unwrap();
    let settings = crate::state::settings::load(&Default::default(), Some(&saved)).unwrap();
    assert!(!settings.emmet_enabled && !settings.emmet_jsx);
}

fn assert_emmet_disabled_composing_tab(
    cx: &mut TestAppContext,
    file: &str,
    text: &str,
    configure: impl FnOnce(&mut Foundation),
) {
    let composing_tab = |owner: &Entity<Foundation>, visual: &mut VisualTestContext| {
        visual.update(|window, app| {
            owner.update(app, |view, cx| {
                view.replace_and_mark_text_in_range(None, "div", None, window, cx);
            });
        });
        owner.read_with(visual, |view, _| assert!(view.composition().is_some()));
        visual.simulate_keystrokes("tab");
        owner.read_with(visual, |view, _| assert!(view.composition().is_none()));
        state(owner, visual)
    };
    let (_plain_root, plain, mut plain_visual) = setup(cx, "a.txt", text);
    let prior = composing_tab(&plain, &mut plain_visual);
    assert_editor(&plain, &plain_visual, &text.replacen('|', "\t|", 1));

    let (_root, owner, mut visual) = setup(cx, file, text);
    owner.update(&mut visual, |view, _| configure(view));
    assert_eq!(composing_tab(&owner, &mut visual), prior);
}

#[gpui::test]
fn fix_b8_emmet_disabled_does_not_intercept_marked_tab(cx: &mut TestAppContext) {
    assert_emmet_disabled_composing_tab(cx, "a.html", "<p>|</p>", |view| {
        view.settings.emmet_enabled = false;
    });
}

#[gpui::test]
fn fix_b8_jsx_emmet_disabled_does_not_intercept_marked_tab(cx: &mut TestAppContext) {
    assert_emmet_disabled_composing_tab(cx, "a.tsx", "const x = <p>|</p>;", |view| {
        view.settings.emmet_enabled = true;
        view.settings.emmet_jsx = false;
    });
}
