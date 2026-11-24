//! Snippet duties and key routing through the registered editor input handler.
use crate::{
    foundation::Foundation,
    input::tests::state,
    state::{
        completion::{self, Additional, ResolveState, ResolvedAnswer},
        completion_accept::AcceptItem,
    },
    theme_adapter::{ThemeAdapter, color},
};
use gpui::{Entity, EntityInputHandler, TestAppContext, VisualTestContext};
use std::time::Duration;
use tempest_text::{Change, EditKind, Selection, SelectionSet, Transaction};

struct Fixture {
    _server: crate::state::lsp::tests::Fixture,
    temp: tempfile::TempDir,
}
impl Fixture {
    fn path(&self) -> &std::path::Path {
        self.temp.path()
    }
}
fn setup(cx: &mut TestAppContext, text: &[u8]) -> (Fixture, Entity<Foundation>, VisualTestContext) {
    cx.executor().allow_parking();
    let server = crate::state::lsp::tests::Fixture::new(false);
    let (temp, owner, mut v) = crate::input::tests::setup(cx, text);
    owner.update(&mut v, |view, cx| {
        view.lsp_environment = server.environment.clone();
        view.open_project(server.root.clone(), cx);
        view.begin_folder_trust(server.temp.path().join("trust"), cx);
    });
    wait(&owner, &mut v, |view| view.trust_dialog_visible());
    owner.update(&mut v, |view, cx| view.answer_folder_trust(true, cx));
    wait(&owner, &mut v, |view| view.language_server_ready());
    v.update(|window, _| window.activate_window());
    v.run_until_parked();
    (
        Fixture {
            _server: server,
            temp,
        },
        owner,
        v,
    )
}
fn wait(
    owner: &Entity<Foundation>,
    v: &mut VisualTestContext,
    ready: impl Fn(&Foundation) -> bool,
) {
    for _ in 0..8000 {
        v.update(|window, app| window.simulate_next_frame(app));
        v.run_until_parked();
        if owner.read_with(v, |view, _| ready(view)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("language server did not settle");
}

fn offer(view: &mut Foundation, text: &str, snippet: bool) {
    let doc = view
        .documents
        .get_mut(view.documents.active.unwrap())
        .unwrap();
    let mut item = completion::tests::payload("function");
    item.insert = text.into();
    item.snippet = snippet;
    let start = doc.selections.selections[0].range().start;
    let query = doc
        .buffer
        .as_ref()
        .unwrap()
        .slice(start..doc.selections.selections[0].head)
        .unwrap()
        .to_string();
    if !query.is_empty() {
        item.filter_text = query;
    }
    let current = view.signature_current().unwrap();
    let doc = view
        .documents
        .get_mut(view.documents.active.unwrap())
        .unwrap();
    let request = doc
        .completion
        .begin(&current, start, doc.selections.selections[0].head, true);
    let list = completion::List::prepare(
        doc.completion.next_list_id(),
        &request,
        crate::state::lsp::CompletionAnswer {
            version: doc.version,
            items: vec![crate::state::lsp::ItemAnswer {
                payload: item,
                ranges: completion::ItemRanges {
                    version: doc.version,
                    main: completion::MainEdit::Default { invalid: false },
                    additional: Additional::Valid(vec![]),
                },
            }],
            incomplete: false,
            truncated: false,
        },
    );
    assert!(doc.completion.adopt(
        list,
        &current,
        doc.buffer.as_ref().unwrap(),
        doc.selections.selections[0].head,
        false
    ));
    let list = doc.completion.showing.as_mut().unwrap();
    let ranked = list.rank(|| false).unwrap();
    assert!(list.apply_ranked(ranked));
}

fn accept(owner: &Entity<Foundation>, v: &mut VisualTestContext, snippet: &str) {
    owner.update(v, |view, _| offer(view, snippet, true));
    v.simulate_keystrokes("tab");
    assert!(active(owner, v));
}

fn ranges(owner: &Entity<Foundation>, v: &VisualTestContext) -> Vec<Vec<std::ops::Range<usize>>> {
    owner.read_with(v, |view, _| {
        view.documents
            .active()
            .unwrap()
            .snippet
            .as_ref()
            .unwrap()
            .stops
            .clone()
    })
}

fn active(owner: &Entity<Foundation>, v: &VisualTestContext) -> bool {
    owner.read_with(v, |view, _| {
        view.documents.active().unwrap().snippet.is_some()
    })
}

#[gpui::test]
fn accepting_a_function_selects_its_first_placeholder(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    accept(&owner, &mut v, "format(${1:value}, ${2:options})$0");
    assert_eq!(
        state(&owner, &v),
        (
            "format(value, options)".into(),
            Selection {
                anchor: 7,
                head: 12
            }
        )
    );
    assert!(active(&owner, &v));
}

#[gpui::test]
fn tab_and_shift_tab_move_between_stops(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    accept(&owner, &mut v, "f(${1:a}, ${2:b})$0");
    v.simulate_keystrokes("tab");
    assert_eq!(state(&owner, &v).1.range(), 5..6);
    v.simulate_keystrokes("shift-tab");
    assert_eq!(state(&owner, &v).1.range(), 2..3);
}

#[gpui::test]
fn the_last_stop_ends_the_session(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    accept(&owner, &mut v, "f(${1:a})$0");
    v.simulate_keystrokes("tab");
    assert_eq!(state(&owner, &v).1, Selection::caret(4));
    assert!(!active(&owner, &v));
}

#[gpui::test]
fn typing_inside_a_placeholder_keeps_the_session_and_extends_it(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    accept(&owner, &mut v, "f(${1:a}, ${2:b})$0");
    v.simulate_input("long");
    assert_eq!(
        ranges(&owner, &v),
        vec![vec![2..6], vec![8..9], vec![10..10]]
    );
    // A transaction applied without any shell caller must move the same state.
    owner.update(&mut v, |view, _| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        let tx = Transaction::new(
            vec![Change::new(6..6, "er")],
            doc.selections.clone(),
            SelectionSet::caret(8),
        );
        doc.apply(&tx, EditKind::Typing, Duration::ZERO).unwrap();
        assert_eq!(
            doc.snippet.as_ref().unwrap().stops,
            vec![vec![2..8], vec![10..11], vec![12..12]]
        );
    });
    v.simulate_keystrokes("tab");
    assert_eq!(state(&owner, &v).1.range(), 10..11);
}

#[gpui::test]
fn mirrors_receive_the_same_edit(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    accept(&owner, &mut v, "${1:name} = $1$0");
    v.simulate_input("word");
    assert_eq!(state(&owner, &v).0, "word = word");
    assert_eq!(ranges(&owner, &v), vec![vec![0..4, 7..11], vec![11..11]]);
    v.simulate_input("s");
    assert_eq!(state(&owner, &v).0, "words = words");
}

#[gpui::test]
fn adjacent_mirrors_keep_separate_ranges_after_typing(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    accept(&owner, &mut v, "${1:x}$1 ${2:z}$0");
    v.simulate_input("yy");
    assert_eq!(state(&owner, &v).0, "yyyy z");
    assert_eq!(
        ranges(&owner, &v),
        vec![vec![0..2, 2..4], vec![5..6], vec![6..6]]
    );
    v.simulate_input("s");
    assert_eq!(state(&owner, &v).0, "yysyys z");
    assert_eq!(ranges(&owner, &v)[0], vec![0..3, 3..6]);
    v.simulate_keystrokes("left left left");
    v.simulate_input("q");
    assert_eq!(state(&owner, &v).0, "qyysqyys z");
    assert_eq!(ranges(&owner, &v)[0], vec![0..4, 4..8]);
}

#[gpui::test]
fn adjacent_mirrors_still_replace_each_mirror_after_revisiting(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    accept(&owner, &mut v, "${1:x}$1 ${2:z}$0");
    v.simulate_input("yy");
    v.simulate_keystrokes("tab shift-tab");
    v.simulate_input("a");
    assert_eq!(state(&owner, &v).0, "aa z");
}

#[gpui::test]
fn replacing_an_outer_placeholder_removes_the_inner_stop(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    accept(&owner, &mut v, "${1:outer ${2:inner}} ${3:next}$0");
    v.simulate_input("new");
    assert_eq!(ranges(&owner, &v).len(), 3);
    v.simulate_keystrokes("tab");
    assert_eq!(state(&owner, &v).1.range(), 4..8);
}

#[gpui::test]
fn tab_selects_an_unedited_inner_stop(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    accept(&owner, &mut v, "${1:outer ${2:inner}}$0");
    v.simulate_keystrokes("tab");
    assert_eq!(state(&owner, &v).1.range(), 6..11);
}

#[gpui::test]
fn a_click_into_one_mirror_ends_the_session(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    accept(&owner, &mut v, "${1:name} = $1$0");
    owner.update(&mut v, |view, cx| view.select_at(1, false, false, cx));
    v.run_until_parked();
    assert!(!active(&owner, &v));
}

#[gpui::test]
fn an_edit_outside_the_stops_ends_the_session(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    accept(&owner, &mut v, "f(${1:name})$0");
    owner.update(&mut v, |view, _| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        let tx = Transaction::new(
            vec![Change::new(0..0, "x")],
            doc.selections.clone(),
            SelectionSet::caret(1),
        );
        doc.apply(&tx, EditKind::Isolated, Duration::ZERO).unwrap();
        assert!(doc.snippet.is_none());
    });
}

#[gpui::test]
fn escape_ends_the_session_and_keeps_the_selection(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    accept(&owner, &mut v, "${1:name} = $1$0");
    let before = owner.read_with(&v, |view, _| {
        view.documents.active().unwrap().selections.clone()
    });
    v.simulate_keystrokes("escape");
    assert!(!active(&owner, &v));
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.active().unwrap().selections, before)
    });
}

#[gpui::test]
fn tab_with_the_popup_open_accepts_instead_of_moving(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    accept(&owner, &mut v, "f(${1:a}, ${2:b})$0");
    accept(&owner, &mut v, "${1:replacement}$0");
    assert_eq!(state(&owner, &v).0, "f(replacement, b)");
    assert_eq!(state(&owner, &v).1.range(), 2..13);
}

#[gpui::test]
fn a_plain_accept_keeps_tab_stepping_through_the_placeholders(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    accept(&owner, &mut v, "f(${1:a}, ${2:b})$0");
    owner.update(&mut v, |view, _| offer(view, "alpha", false));
    v.simulate_keystrokes("tab tab");
    let (text, selection) = state(&owner, &v);
    assert_eq!(text, "f(alpha, b)");
    assert_eq!(selection.range(), 9..10);
    assert!(active(&owner, &v));
}

#[gpui::test]
fn a_snippet_without_stops_keeps_outer_tab_navigation(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = crate::input::tests::setup(cx, b"");
    accept_local_snippet(&owner, &mut v, "f(${1:a}, ${2:b})$0");
    accept_local_snippet(&owner, &mut v, "g()");
    v.simulate_keystrokes("tab");
    let (text, selection) = state(&owner, &v);
    assert_eq!(selection.range(), 7..8);
    assert_eq!(text, "f(g(), b)");
}

#[gpui::test]
fn a_snippet_with_only_a_final_stop_keeps_outer_tab_navigation(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = crate::input::tests::setup(cx, b"");
    accept_local_snippet(&owner, &mut v, "f(${1:a}, ${2:b})$0");
    accept_local_snippet(&owner, &mut v, "now()$0");
    v.simulate_keystrokes("tab");
    let (text, selection) = state(&owner, &v);
    assert_eq!(selection.range(), 9..10);
    assert_eq!(text, "f(now(), b)");
}

#[gpui::test]
fn a_snippet_over_the_mirror_limit_keeps_outer_tab_navigation(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = crate::input::tests::setup(cx, b"");
    accept_local_snippet(&owner, &mut v, "f(${1:a}, ${2:b})$0");
    let snippet = format!("${{1:x}}{}$0", "$1".repeat(SelectionSet::MAX));
    accept_local_snippet(&owner, &mut v, &snippet);
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.active().unwrap().completion.accept_logs, 1);
    });
    v.simulate_keystrokes("tab");
    let (text, selection) = state(&owner, &v);
    let inserted = "x".repeat(SelectionSet::MAX + 1);
    let next = 4 + inserted.len();
    assert_eq!(selection.range(), next..next + 1);
    assert_eq!(text, format!("f({inserted}, b)"));
}

#[gpui::test]
fn a_snippet_with_a_skipped_caret_keeps_outer_tab_navigation(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = crate::input::tests::setup(cx, b"");
    accept_local_snippet(&owner, &mut v, "f(${1:a}, ${2:b}); g($1)$0");
    owner.update(&mut v, |view, _| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        // The secondary caret is still inside its mirror, but the preceding
        // byte is `(` instead of the primary's replaced text `a`.
        doc.selections.selections[1] = Selection::caret(11);
    });
    accept_local_snippet(&owner, &mut v, "now(${1:value})$0");
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.completion.accept_logs, 1);
        assert_eq!(doc.selections.selections[1], Selection::caret(20));
    });
    v.simulate_keystrokes("tab");
    let (text, selection) = state(&owner, &v);
    assert_eq!(selection.range(), 14..15);
    assert_eq!(text, "f(now(value), b); g(a)");
}

fn accept_local_snippet(owner: &Entity<Foundation>, v: &mut VisualTestContext, text: &str) {
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            let range = doc.selections.selections[0].range();
            let mut item = completion::tests::payload("function");
            item.insert = text.into();
            item.snippet = true;
            if !range.is_empty() {
                item.filter_text = doc
                    .buffer
                    .as_ref()
                    .unwrap()
                    .slice(range.clone())
                    .unwrap()
                    .to_string();
            }
            completion::tests::showing(doc, vec![item], range.start);
            let list = doc.completion.showing.as_mut().unwrap();
            assert!(list.apply_ranked(list.rank(|| false).unwrap()));
            assert!(view.accept_completion(window, cx));
        });
    });
}

#[gpui::test]
fn a_skipped_caret_with_repeated_inner_placeholders_keeps_outer_tab_navigation(
    cx: &mut TestAppContext,
) {
    let (_temp, owner, mut v) = crate::input::tests::setup(cx, b"");
    accept_local_snippet(&owner, &mut v, "f(${1:a}, ${2:b}); g($1)$0");
    assert_eq!(ranges(&owner, &v)[0], [2..3, 11..12]);

    accept_local_snippet(&owner, &mut v, "now(${1:value}, $1)$0");
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.completion.accept_logs, 1);
        assert_eq!(
            doc.selections.selections,
            [
                Selection::caret(19),
                Selection {
                    anchor: 27,
                    head: 28,
                },
            ]
        );
        assert!(doc.snippet.is_some());
    });

    v.simulate_keystrokes("tab");
    let (text, selection) = state(&owner, &v);
    assert_eq!(selection.range(), 21..22);
    assert_eq!(text, "f(now(value, value), b); g(a)");
}

#[gpui::test]
fn repeated_final_stops_keep_outer_tab_navigation(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = crate::input::tests::setup(cx, b"");
    accept_local_snippet(&owner, &mut v, "f(${1:a}, ${2:b})$0");

    accept_local_snippet(&owner, &mut v, "g($0, $0)");
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.selections.selections, [Selection::caret(4)]);
        assert!(doc.snippet.is_some());
    });

    v.simulate_keystrokes("tab");
    let (text, selection) = state(&owner, &v);
    assert_eq!(selection.range(), 9..10);
    assert_eq!(text, "f(g(, ), b)");
}

#[gpui::test]
fn a_snippet_accept_replaces_the_outer_session(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    accept(&owner, &mut v, "f(${1:a}, ${2:b})$0");
    accept(&owner, &mut v, "g(${1:c}, ${2:d})$0");
    v.simulate_keystrokes("tab");
    assert_eq!(state(&owner, &v).1.range(), 7..8);
    v.simulate_keystrokes("tab");
    assert_eq!(
        state(&owner, &v),
        ("f(g(c, d), b)".into(), Selection::caret(9))
    );
    assert!(!active(&owner, &v));
}

#[gpui::test]
fn a_snippet_at_two_carets_gives_each_stop_two_ranges(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"\n");
    v.simulate_keystrokes("alt-cmd-down");
    accept(&owner, &mut v, "f(${1:a}, ${2:b})$0");
    let stops = ranges(&owner, &v);
    assert!(stops.iter().all(|stop| stop.len() == 2));
    assert_eq!(
        state(&owner, &v).1.range(),
        10..11,
        "primary stays on the second line"
    );
    v.simulate_keystrokes("tab");
    assert_eq!(state(&owner, &v).1.range(), 13..14);
}

#[gpui::test]
fn type_tab_type_undo_restores_text_and_ends_the_session(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    accept(&owner, &mut v, "${1:}$2$0");
    v.simulate_input("first");
    v.simulate_keystrokes("tab");
    v.simulate_input("second");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, "first");
    assert!(!active(&owner, &v));
}

#[gpui::test]
fn undo_inside_a_stop_ends_the_session(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    accept(&owner, &mut v, "${1:a}$0");
    v.simulate_input("n");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, "a");
    assert!(!active(&owner, &v));
}

#[gpui::test]
fn undo_removes_accept_and_import_together_and_redo_does_not_restart_the_session(
    cx: &mut TestAppContext,
) {
    let (_temp, owner, mut v) = setup(cx, b"\nf");
    v.simulate_keystrokes("cmd-end");
    owner.update(&mut v, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.selections = SelectionSet::caret(2);
        let mut payload = completion::tests::payload("f");
        payload.insert = "f(${1:x})$0".into();
        payload.snippet = true;
        completion::tests::showing(doc, vec![payload], 1);
        let item = AcceptItem::from_list(doc.completion.showing.as_ref().unwrap(), 0).unwrap();
        let answer = ResolvedAnswer {
            version: doc.version,
            identity: item.identity,
            text: None,
            detail: None,
            documentation: None,
            edit_text: None,
            edit_range: None,
            additional: Additional::Valid(vec![(0..0, "import { f } from './f';\n".into())]),
        };
        doc.hold_pending_accept(item, ResolveState::Resolved(answer), Duration::ZERO, true)
            .unwrap();
        assert!(view.drain_pending_accept(cx));
    });
    v.run_until_parked();
    assert!(active(&owner, &v));
    assert_eq!(state(&owner, &v).0, "import { f } from './f';\n\nf(x)");
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, "\nf");
    assert!(!active(&owner, &v));
    v.simulate_keystrokes("cmd-shift-z");
    assert_eq!(state(&owner, &v).0, "import { f } from './f';\n\nf(x)");
    assert!(!active(&owner, &v));
}

#[gpui::test]
fn tab_creates_no_history_entry_and_notifies_once(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    accept(&owner, &mut v, "${1:a} ${2:b}$0");
    v.run_until_parked();
    let version = owner.read_with(&v, |view, _| {
        view.documents.active().unwrap().history.version()
    });
    crate::language::SELECTION_NOTIFICATIONS.with(|count| count.set(0));
    v.simulate_keystrokes("tab");
    v.run_until_parked();
    assert_eq!(
        crate::language::SELECTION_NOTIFICATIONS.with(|count| count.get()),
        1
    );
    owner.read_with(&v, |view, _| {
        assert_eq!(view.documents.active().unwrap().history.version(), version)
    });
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, "");
}

#[gpui::test]
fn telex_inside_a_placeholder_commits_at_every_mirror(cx: &mut TestAppContext) {
    for unmark in [false, true] {
        let (_temp, owner, mut v) = setup(cx, b"");
        accept(&owner, &mut v, "${1:name} = $1$0");
        for text in ["tie", "tiê", "tiếng"] {
            v.update(|window, app| {
                owner.update(app, |view, cx| {
                    view.replace_and_mark_text_in_range(None, text, None, window, cx)
                })
            });
            assert_eq!(
                state(&owner, &v).0,
                "name = name",
                "preview never changes committed text"
            );
            assert!(active(&owner, &v));
        }
        v.update(|window, app| {
            owner.update(app, |view, cx| {
                if unmark {
                    view.unmark_text(window, cx);
                } else {
                    view.replace_text_in_range(None, "tiếng", window, cx);
                }
            })
        });
        v.run_until_parked();
        assert_eq!(state(&owner, &v).0, "tiếng = tiếng");
        assert_eq!(ranges(&owner, &v), vec![vec![0..7, 10..17], vec![17..17]]);
        v.simulate_keystrokes("tab");
        assert_eq!(state(&owner, &v).1, Selection::caret(17));
    }
}

#[gpui::test]
fn leaving_the_document_ends_the_session(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = setup(cx, b"");
    accept(&owner, &mut v, "${1:a}$0");
    let path = temp.path().join("other.ts");
    std::fs::write(&path, "other").unwrap();
    owner.update(&mut v, |view, cx| {
        view.open_document(path, cx);
    });
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert!(view.documents.tabs.iter().all(|doc| doc.snippet.is_none()))
    });
}

#[gpui::test]
fn policy_transitions_end_the_snippet_session(cx: &mut TestAppContext) {
    let mut remains = Vec::new();
    let mut after_tab = Vec::new();
    for read_only in [true, false] {
        let (_temp, owner, mut v) = setup(cx, b"");
        accept(&owner, &mut v, "f(${1:a}, ${2:b})$0");
        owner.update(&mut v, |view, cx| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            if read_only {
                doc.read_only_reason = Some("became read only".into());
            } else {
                doc.mode = crate::state::file_policy::FileMode::Large {
                    size_bytes: 21_000_000,
                };
            }
            cx.notify();
        });
        v.update(|window, app| window.simulate_next_frame(app));
        v.run_until_parked();
        remains.push(active(&owner, &v));
        v.simulate_keystrokes("tab");
        after_tab.push(state(&owner, &v));
    }
    assert_eq!(remains, [false, false], "read-only then large");
    assert_eq!(after_tab[0].0, "f(a, b)");
    assert_eq!(after_tab[0].1.range(), 2..3);
    assert_eq!(after_tab[1], ("f(    , b)".into(), Selection::caret(6)));
}

#[gpui::test]
fn a_server_restart_keeps_the_session(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    accept(&owner, &mut v, "${1:local}$0");
    let before = ranges(&owner, &v);
    owner.update(&mut v, |view, cx| assert!(view.restart_language_server(cx)));
    assert_eq!(ranges(&owner, &v), before);
    wait(&owner, &mut v, |view| view.language_server_ready());
    assert_eq!(ranges(&owner, &v), before);
    if let Some(session) = owner.update(&mut v, |view, _| view.take_language_server_for_shutdown())
    {
        crate::state::lsp::tests::runtime().block_on(session.shutdown());
    }
    v.run_until_parked();
}

#[gpui::test]
fn tab_outside_a_session_still_indents(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    v.simulate_keystrokes("tab");
    assert_eq!(state(&owner, &v).0, "    ");
}

#[gpui::test]
fn placeholder_fills_and_the_active_outline_use_their_tokens_and_paint_order(
    cx: &mut TestAppContext,
) {
    let (_temp, owner, mut v) = setup(cx, b"");
    accept(&owner, &mut v, "${1:first} ${2:second}$0");
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            doc.find.ranges = std::sync::Arc::new(vec![0..5]);
            doc.find.current = Some(0..5);
            view.open_find(window, cx);
            view.focus_editor(window, cx);
        })
    });
    v.run_until_parked();
    v.update(|window, app| {
        let a = app.global::<ThemeAdapter>();
        let quads = window.painted_quads();
        let fill = quads
            .iter()
            .position(|q| q.background == color(a.theme.color.editor_snippet_placeholder).into())
            .unwrap();
        let matched = quads
            .iter()
            .position(|q| q.background == color(a.theme.color.editor_find_match_current).into())
            .unwrap();
        let selected = quads
            .iter()
            .position(|q| q.background == color(a.theme.color.editor_selection).into())
            .unwrap();
        let outlined = quads
            .iter()
            .position(|q| {
                q.border_color == color(a.theme.color.editor_snippet_placeholder_active).into()
            })
            .unwrap();
        let find_outline = quads
            .iter()
            .position(|q| {
                q.border_color == color(a.theme.color.editor_find_match_current_border).into()
            })
            .unwrap();
        assert!(
            fill < matched && matched < selected && selected < outlined && outlined < find_outline
        );
        assert_eq!(
            quads[outlined].border_widths.top,
            (a.scales.border.hairline * window.scale_factor()).into()
        );
        assert_eq!(
            quads
                .iter()
                .filter(|q| q.background == color(a.theme.color.editor_snippet_placeholder).into())
                .count(),
            2
        );
    });
}

#[gpui::test]
fn a_composition_inside_a_placeholder_keeps_tab_for_the_input_method(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"");
    accept(&owner, &mut v, "f(${1:a}, ${2:b})$0");
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "ê", None, window, cx)
        })
    });
    v.simulate_keystrokes("tab->ế");
    v.run_until_parked();
    assert_eq!(state(&owner, &v).0, "f(ế, b)");
    assert!(owner.read_with(&v, |view, _| view.composition().is_none()));
    assert!(active(&owner, &v));
    assert_eq!(ranges(&owner, &v), vec![vec![2..5], vec![7..8], vec![9..9]]);
    v.simulate_keystrokes("tab");
    assert_eq!(state(&owner, &v).1.range(), 7..8);
}

#[gpui::test]
fn typing_at_two_carets_extends_both_mirrors_and_undo_redo_never_restart(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"\n");
    v.simulate_keystrokes("alt-cmd-down");
    accept(&owner, &mut v, "f(${1:a}, ${2:b})$0");
    v.simulate_input("xy");
    assert_eq!(state(&owner, &v).0, "f(xy, b)\nf(xy, b)");
    let mut first = ranges(&owner, &v)[0].clone();
    first.sort_by_key(|range| range.start);
    assert_eq!(first, vec![2..4, 11..13]);
    v.simulate_keystrokes("tab");
    assert_eq!(state(&owner, &v).1.range(), 15..16);
    v.simulate_keystrokes("shift-tab");
    assert_eq!(state(&owner, &v).1.range(), 11..13);
    // Typing over a selection is its own step, as outside a session.
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, "f(x, b)\nf(x, b)");
    assert!(!active(&owner, &v));
    v.simulate_keystrokes("cmd-z");
    assert_eq!(state(&owner, &v).0, "f(a, b)\nf(a, b)");
    v.simulate_keystrokes("cmd-shift-z cmd-shift-z");
    assert_eq!(state(&owner, &v).0, "f(xy, b)\nf(xy, b)");
    assert!(!active(&owner, &v));
}

#[gpui::test]
fn adding_a_caret_outside_the_stops_ends_the_session(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(cx, b"\n");
    accept(&owner, &mut v, "f(${1:a}, ${2:b})$0");
    v.simulate_keystrokes("alt-cmd-down");
    v.simulate_keystrokes("tab");
    assert!(!active(&owner, &v));
    owner.read_with(&v, |view, _| {
        assert_eq!(
            view.documents.active().unwrap().selections.selections.len(),
            2
        )
    });
    assert_ne!(state(&owner, &v).1.range(), 5..6, "tab did not step a stop");
}

#[gpui::test]
fn final_tab_crosses_both_adjacent_replacements(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = crate::input::tests::setup(cx, b"");
    v.update(|window, app| {
        owner.update(app, |view, cx| {
            let mut item = completion::tests::payload("function");
            item.insert = "${1:x$0y}$1".into();
            item.snippet = true;
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            completion::tests::showing(doc, vec![item], 0);
            let list = doc.completion.showing.as_mut().unwrap();
            assert!(list.apply_ranked(list.rank(|| false).unwrap()));
            assert!(view.accept_completion(window, cx));
        });
    });
    assert_eq!(ranges(&owner, &v), [vec![0..2, 2..4], vec![1..1]]);
    v.simulate_input("b");
    assert_eq!(state(&owner, &v).0, "bb");
    v.simulate_keystrokes("tab");
    assert_eq!(state(&owner, &v).1, Selection::caret(2));
    assert!(!active(&owner, &v));
}
