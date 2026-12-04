use gpui::{Entity, EntityInputHandler, TestAppContext, VisualTestContext};
use tempest_text::{Selection, SelectionSet};

use crate::{
    foundation::Foundation,
    input::tests::{setup_document, state},
    state::snippet::SnippetSession,
};

fn setup(
    cx: &mut TestAppContext,
    file: &str,
    marked: &str,
) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    let caret = marked.find('|').unwrap();
    let (root, owner, mut visual) =
        setup_document(cx, file, marked.replacen('|', "", 1).as_bytes());
    owner.update(&mut visual, |view, cx| {
        view.select_at(caret, false, false, cx)
    });
    visual.run_until_parked();
    (root, owner, visual)
}

fn input(owner: &Entity<Foundation>, v: &mut VisualTestContext, text: &str) {
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_text_in_range(None, text, window, cx)
        });
    });
}

fn mark(owner: &Entity<Foundation>, v: &mut VisualTestContext, text: &str) {
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, text, None, window, cx)
        });
    });
}

fn assert_marked(owner: &Entity<Foundation>, v: &mut VisualTestContext, expected: bool) {
    owner.read_with(v, |view, _| {
        assert_eq!(view.composition().is_some(), expected)
    });
}

fn assert_edit(owner: &Entity<Foundation>, v: &VisualTestContext, marked: &str) {
    let caret = marked.find('|').unwrap();
    assert_eq!(
        state(owner, v),
        (marked.replacen('|', "", 1), Selection::caret(caret))
    );
    owner.read_with(v, |view, _| {
        assert_eq!(
            view.documents.active().unwrap().selections.selections.len(),
            1
        );
    });
}

#[gpui::test]
fn typing_completes_open_and_closing_tags_in_one_input_transaction(cx: &mut TestAppContext) {
    let (_root, owner, mut v) = setup(cx, "a.html", "<section|");
    input(&owner, &mut v, ">");
    assert_edit(&owner, &v, "<section>|</section>");
    v.simulate_keystrokes("cmd-z");
    assert_edit(&owner, &v, "<section|");

    let (_root, owner, mut v) = setup(cx, "a.html", "<div><span>hello<|</div>");
    input(&owner, &mut v, "/");
    assert_edit(&owner, &v, "<div><span>hello</span>|</div>");
    v.simulate_keystrokes("cmd-z");
    assert_edit(&owner, &v, "<div><span>hello<|</div>");
}

#[gpui::test]
fn auto_close_ignores_self_closing_void_paired_and_non_html_tags(cx: &mut TestAppContext) {
    for (file, from, to) in [
        ("a.html", "<br|", "<br>|"),
        ("a.html", "<img /|", "<img />|"),
        ("a.html", "<section|</section>", "<section>|</section>"),
        ("a.html", "<p title=\"|\" >", "<p title=\">|\" >"),
        ("a.tsx", "<section|", "<section>|"),
        ("a.jsx", "<section|", "<section>|"),
    ] {
        let (_root, owner, mut v) = setup(cx, file, from);
        input(&owner, &mut v, ">");
        assert_edit(&owner, &v, to);
    }
}

#[gpui::test]
fn explicit_range_multi_caret_and_composed_closer_do_not_auto_close(cx: &mut TestAppContext) {
    let (_root, owner, mut v) = setup(cx, "a.html", "<main|");
    mark(&owner, &mut v, ">");
    v.update(|window, app| {
        owner.update(app, |view, cx| view.unmark_text(window, cx));
    });
    assert_edit(&owner, &v, "<main>|");
    v.simulate_keystrokes("cmd-z");
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_text_in_range(Some(5..5), ">", window, cx)
        });
    });
    assert_edit(&owner, &v, "<main>|");

    let (_root, owner, mut v) = setup(cx, "a.html", "<main|\n<main");
    owner.update(&mut v, |view, _| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.selections.selections.push(Selection::caret(11));
    });
    input(&owner, &mut v, ">");
    assert_eq!(state(&owner, &v).0, "<main>\n<main>");
}

#[gpui::test]
fn both_directions_keep_the_primary_caret_and_one_undo_group(cx: &mut TestAppContext) {
    for (before, middle, after) in [
        (
            "<d|iv>text</div>",
            "<déli|iv>text</déliiv>",
            "<dé|iv>text</déiv>",
        ),
        (
            "<div>text</d|iv>",
            "<déliiv>text</déli|iv>",
            "<déiv>text</dé|iv>",
        ),
    ] {
        let (_root, owner, mut v) = setup(cx, "a.html", before);
        input(&owner, &mut v, "éli");
        assert_edit(&owner, &v, middle);
        v.simulate_keystrokes("backspace backspace");
        assert_edit(&owner, &v, after);
        v.simulate_keystrokes("cmd-z");
        assert_edit(&owner, &v, before);
        v.simulate_keystrokes("cmd-shift-z");
        assert_edit(&owner, &v, after);
    }
}

#[gpui::test]
fn mirror_sends_both_changes_and_caret_leave_ends_the_undo_group(cx: &mut TestAppContext) {
    let (_root, owner, mut v) = setup(cx, "a.html", "<ul|>x</ul>");
    owner.update(&mut v, |view, _| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.web_edits = Some(Vec::new());
    });
    input(&owner, &mut v, "l");
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        let [record] = doc.web_edits.as_ref().unwrap().as_slice() else {
            panic!("server must receive one ordinary edit transaction");
        };
        assert_eq!(record.edits.len(), 2);
        assert!(record.edits.iter().all(|edit| edit.inserted_text == "l"));
    });
    v.simulate_keystrokes("right left");
    input(&owner, &mut v, "a");
    assert_edit(&owner, &v, "<ulla|>x</ulla>");
    v.simulate_keystrokes("cmd-z");
    assert_edit(&owner, &v, "<ull|>x</ull>");
}

#[gpui::test]
fn a_mismatched_pair_is_left_alone_and_escape_ends_a_match(cx: &mut TestAppContext) {
    let (_root, owner, mut v) = setup(cx, "a.html", "<ul|>x</ol>");
    input(&owner, &mut v, "a");
    assert_edit(&owner, &v, "<ula|>x</ol>");

    let (_root, owner, mut v) = setup(cx, "a.html", "<ul|>x</ul>");
    input(&owner, &mut v, "l");
    v.simulate_keystrokes("escape");
    input(&owner, &mut v, "a");
    assert_edit(&owner, &v, "<ulla|>x</ull>");
}

#[gpui::test]
fn tab_ends_the_tag_mirror_and_reaches_normal_indent(cx: &mut TestAppContext) {
    let (_root, owner, mut v) = setup(cx, "a.html", "<ul|>x</ul>");
    input(&owner, &mut v, "l");
    v.simulate_keystrokes("tab");
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.tag_mirror().is_none() && doc.snippet.is_none());
        let text = doc.buffer.as_ref().unwrap().serialize();
        assert_ne!(text, "<ull>x</ull>");
        assert_eq!(
            text.chars()
                .filter(|ch| !ch.is_whitespace())
                .collect::<String>(),
            "<ull>x</ull>"
        );
    });
}

#[gpui::test]
fn an_expansion_with_tab_stops_keeps_ownership_of_a_tag_name(cx: &mut TestAppContext) {
    let (_root, owner, mut v) = setup(cx, "a.html", "<ul|>x</ul>");
    owner.update(&mut v, |view, _| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        // W12 installs this same snippet session when an expansion supplies stops.
        doc.selections = SelectionSet::caret(3);
        doc.snippet =
            SnippetSession::start(vec![vec![1..3], vec![4..5], vec![10..10]], &doc.selections);
        assert!(doc.snippet.is_some());
    });
    input(&owner, &mut v, "l");
    assert_edit(&owner, &v, "<ull|>x</ul>");
    v.simulate_keystrokes("tab");
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.tag_mirror().is_none());
        assert_eq!(doc.snippet.as_ref().unwrap().current, 1);
        assert_eq!(doc.selections.selections[0].range(), 5..6);
    });
}

#[gpui::test]
fn marked_tag_text_is_provisional_and_enter_escape_and_tab_resolve_it(cx: &mut TestAppContext) {
    for (key, after) in [
        ("enter", "<p-tiế|>x</p-tiế>"),
        ("escape", "<p-|>x</p->"),
        ("tab", "<p-tiế|>x</p-tiế>"),
    ] {
        let (_root, owner, mut v) = setup(cx, "a.html", "<p|>x</p>");
        input(&owner, &mut v, "-");
        mark(&owner, &mut v, "tie");
        mark(&owner, &mut v, "tiế");
        assert_marked(&owner, &mut v, true);
        assert_edit(&owner, &v, "<p-|>x</p->");
        owner.read_with(&v, |view, _| {
            assert_eq!(
                view.visible_snapshot().unwrap().0.serialize(),
                "<p-tiế>x</p->"
            );
        });
        v.simulate_keystrokes(key);
        assert_marked(&owner, &mut v, false);
        assert_edit(&owner, &v, after);
        owner.read_with(&v, |view, _| {
            assert_eq!(
                view.documents.active().unwrap().tag_mirror().is_some(),
                key == "enter"
            );
        });
        v.simulate_keystrokes("cmd-z");
        assert_edit(&owner, &v, "<p|>x</p>");
    }
}

#[gpui::test]
fn the_first_edit_of_a_close_name_can_be_a_telex_commit(cx: &mut TestAppContext) {
    let (_root, owner, mut v) = setup(cx, "a.html", "<p>x</p|>");
    mark(&owner, &mut v, "tien");
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_text_in_range(None, "tiếng", window, cx)
        });
    });
    assert_edit(&owner, &v, "<ptiếng>x</ptiếng|>");
    v.simulate_keystrokes("cmd-z");
    assert_edit(&owner, &v, "<p>x</p|>");
}

#[gpui::test]
fn replacing_an_entire_name_can_pass_through_an_empty_pair(cx: &mut TestAppContext) {
    let (_root, owner, mut v) = setup(cx, "a.html", "<|ul>text</ul>");
    v.simulate_keystrokes("shift-right shift-right backspace");
    assert_edit(&owner, &v, "<|>text</>");
    input(&owner, &mut v, "o");
    assert_edit(&owner, &v, "<o|>text</o>");
    input(&owner, &mut v, "l");
    assert_edit(&owner, &v, "<ol|>text</ol>");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, "<ul>text</ul>");
}

#[gpui::test]
fn htm_auto_closes_tags(cx: &mut TestAppContext) {
    let (_root, owner, mut v) = setup(cx, "a.htm", "<section|");
    input(&owner, &mut v, ">");
    assert_edit(&owner, &v, "<section>|</section>");
}

#[gpui::test]
fn htm_renames_matching_tags(cx: &mut TestAppContext) {
    let (_root, owner, mut v) = setup(cx, "a.htm", "<span|>text</span>");
    input(&owner, &mut v, "s");
    assert_edit(&owner, &v, "<spans|>text</spans>");
}

#[gpui::test]
fn tag_mirror_and_emmet_tab_do_bounded_work_with_a_stale_tree(cx: &mut TestAppContext) {
    let mut text = String::from("<!doctype html>\n<html lang=\"en\"><body>\n");
    for index in 0..2_000 {
        text.push_str(&format!("<div class=\"item-{index}\">Item {index}</div>\n"));
    }
    text.push_str("</body></html>\n");
    let start = text.find("<div").unwrap();
    let marked = format!("{}|{}", &text[..start], &text[start..]);
    let (_root, owner, mut v) = setup(cx, "a.html", &marked);
    let published = |owner: &Entity<Foundation>, v: &VisualTestContext| {
        owner.read_with(v, |view, _| {
            let doc = view.documents.active().unwrap();
            doc.syntax.tree(doc.version).is_some()
        })
    };
    assert!(published(&owner, &v), "setup publishes the tree");

    // Like the perf workload: an edit, then the key before the background job returns.
    input(&owner, &mut v, "<section");
    assert!(!published(&owner, &v), "the tree is one edit behind");
    let before = tempest_syntax::parser_bytes_read();
    input(&owner, &mut v, ">");
    let auto_close = tempest_syntax::parser_bytes_read() - before;
    assert!(state(&owner, &v).0[start..].starts_with("<section></section><div"));

    owner.update(&mut v, |view, cx| {
        view.select_at(start + "<section".len(), false, false, cx)
    });
    assert!(!published(&owner, &v), "the tree is still behind");
    let before = tempest_syntax::parser_bytes_read();
    input(&owner, &mut v, "x");
    let mirror = tempest_syntax::parser_bytes_read() - before;
    assert!(state(&owner, &v).0[start..].starts_with("<sectionx></sectionx><div"));

    let row = text[..start].lines().count() + 60;
    let line = owner.read_with(&v, |view, _| {
        view.documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .line_to_byte(row)
    });
    owner.update(&mut v, |view, cx| view.select_at(line, false, false, cx));
    input(&owner, &mut v, "div.foo");
    assert!(
        !published(&owner, &v),
        "the tree is behind the abbreviation"
    );
    let before = tempest_syntax::parser_bytes_read();
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.editor_command(crate::state::actions::ActionId::Indent, window, cx)
        });
    });
    let emmet = tempest_syntax::parser_bytes_read() - before;
    assert!(state(&owner, &v).0[line..].starts_with("<div class=\"foo\"></div><div"));

    eprintln!(
        "document {} bytes; parser bytes read per key: auto_close={auto_close} mirror={mirror} emmet={emmet}",
        text.len()
    );
    // Local edits should read only a small fraction of the document.
    let bound = text.len() / 10;
    assert!(
        mirror < bound && emmet < bound,
        "mirror={mirror} emmet={emmet} bound={bound}"
    );
}

#[gpui::test]
fn tag_edits_do_bounded_work_after_an_error_tree_is_published(cx: &mut TestAppContext) {
    let mut text = String::from("<!doctype html>\n<html><body>\n");
    let first = text.len();
    for index in 0..20_000 {
        text.push_str(&format!("<div class=\"item-{index}\">Item {index}</div>\n"));
    }
    text.push_str("</body></html>\n");
    let marked = format!("{}|{}", &text[..first], &text[first..]);
    let (_root, owner, mut v) = setup(cx, "a.html", &marked);

    input(&owner, &mut v, "<section");
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert!(doc.syntax.tree(doc.version).is_some());
    });

    input(&owner, &mut v, ">");
    let second = state(&owner, &v).0.find("<div class=\"item-60\"").unwrap();
    owner.update(&mut v, |view, cx| view.select_at(second, false, false, cx));
    input(&owner, &mut v, "<section");
    let before = tempest_syntax::parser_bytes_read();
    input(&owner, &mut v, ">");
    let auto_close = tempest_syntax::parser_bytes_read() - before;
    assert!(state(&owner, &v).0[second..].starts_with("<section></section><div"));

    owner.update(&mut v, |view, cx| {
        view.select_at(second + "<section".len(), false, false, cx)
    });
    let before = tempest_syntax::parser_bytes_read();
    input(&owner, &mut v, "x");
    let mirror = tempest_syntax::parser_bytes_read() - before;
    assert!(state(&owner, &v).0[second..].starts_with("<sectionx></sectionx><div"));

    let bound = text.len() / 10;
    assert!(
        auto_close < bound && mirror < bound,
        "auto_close={auto_close} mirror={mirror} bound={bound}"
    );
}

#[gpui::test]
fn auto_close_does_bounded_work_with_a_stale_tree(cx: &mut TestAppContext) {
    let lines: Vec<_> = (0..4_000)
        .map(|index| format!("<div class=\"item-{index}\">Item {index}</div>\n"))
        .collect();
    let left = format!("<html><body>\n{}", lines[..2_000].concat());
    let right = format!("{}</body></html>\n", lines[2_000..].concat());
    let (_root, owner, mut v) = setup(cx, "a.html", &format!("{left}|{right}"));
    let current = |v: &VisualTestContext| {
        owner.read_with(v, |view, _| {
            let doc = view.documents.active().unwrap();
            doc.syntax.tree(doc.version).is_some()
        })
    };
    assert!(current(&v));
    input(&owner, &mut v, "<section");
    assert!(!current(&v));
    let before = tempest_syntax::parser_bytes_read();
    input(&owner, &mut v, ">");
    let bytes = tempest_syntax::parser_bytes_read() - before;
    assert_edit(&owner, &v, &format!("{left}<section>|</section>{right}"));
    v.simulate_keystrokes("cmd-z");
    assert_edit(&owner, &v, &format!("{left}<section|{right}"));
    const BOUND: usize = 2 * 32 * 1024;
    eprintln!("auto-close parser bytes read: {bytes}, bound: {BOUND}");
    assert!(
        bytes <= BOUND,
        "auto-close read {bytes} bytes, bound {BOUND}"
    );
}

#[gpui::test]
fn auto_close_fallback_with_a_far_partner_agrees_with_a_current_tree(cx: &mut TestAppContext) {
    let siblings = "<span class='item'>Item</span>\n".repeat(2_300);
    let left = format!("<div id='app'>\n{siblings}");
    // A distant stray close makes the stale tree ineligible for the window.
    let right = format!("{siblings}</aside></div>");
    let marked = format!("{left}|{right}");
    let mut stale_result = None;
    for park in [false, true] {
        let (_root, owner, mut v) = setup(cx, "a.html", &marked);
        input(&owner, &mut v, "<div");
        if park {
            v.run_until_parked();
        }
        owner.read_with(&v, |view, _| {
            let doc = view.documents.active().unwrap();
            assert_eq!(doc.syntax.tree(doc.version).is_some(), park);
        });
        let before = tempest_syntax::parser_bytes_read();
        input(&owner, &mut v, ">");
        let bytes = tempest_syntax::parser_bytes_read() - before;
        assert_edit(&owner, &v, &format!("{left}<div>|{right}"));
        let result = state(&owner, &v);
        if let Some(stale_result) = stale_result {
            assert_eq!(result, stale_result);
            break;
        }
        assert!(
            bytes > 2 * 32 * 1024,
            "the stale case must take the full parse"
        );
        stale_result = Some(result);
    }
}
