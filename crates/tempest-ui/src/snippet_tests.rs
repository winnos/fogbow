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

/// The nesting invariant, checked for every accept shape through real keys.
///
/// Let the outer session's current stop be mirror-complete before an accept.
/// After the accept transaction (main edits, mirrors and additional edits):
/// - when the accept starts a new session, that session replaces the outer one
///   and is mirror-complete at its first stop;
/// - otherwise the outer session is kept, mapped through every edit of the
///   transaction, at the same `current`, with one caret per participating
///   insertion and skipped selections kept, and Tab selects its next stop.
#[cfg(test)]
mod nesting_invariant {
    use super::*;
    use crate::state::completion::{ItemRanges, MainEdit};
    use std::ops::Range;

    const IMPORT: &str = "import { xval } from './x';\n";

    #[derive(Clone, Copy, Debug)]
    enum Prep {
        Selected,
        Type(&'static str),
        TypeSkipEmpty(&'static str, usize),
        TabType(&'static str),
    }

    #[derive(Clone, Debug)]
    enum Expect {
        /// The outer session is kept with these selections and this stop count.
        Outer {
            after: Vec<Range<usize>>,
            stops: usize,
        },
        /// The accept starts a new session that replaces the outer one.
        Inner,
    }

    #[derive(Clone, Debug)]
    struct Case {
        name: &'static str,
        doc: &'static [u8],
        caret: usize,
        outer: &'static str,
        prep: Prep,
        label: &'static str,
        inner: String,
        snippet: bool,
        tsx: bool,
        /// Additional edits, in the coordinates just before the accept.
        import: Option<usize>,
        /// A server main range, in the coordinates just before the accept.
        main: Option<Range<usize>>,
        active_after: Option<Vec<Range<usize>>>,
        text: String,
        expect: Expect,
    }

    fn doc_order(s: &SelectionSet) -> Vec<Range<usize>> {
        let mut r: Vec<_> = s.selections.iter().map(|s| s.range()).collect();
        r.sort_by_key(|r| (r.start, r.end));
        r
    }

    fn show(
        owner: &Entity<Foundation>,
        v: &mut VisualTestContext,
        case: Option<&Case>,
        label: &str,
        text: &str,
        snippet: bool,
    ) {
        v.update(|_, app| {
            owner.update(app, |view, cx| {
                let doc = view
                    .documents
                    .get_mut(view.documents.active.unwrap())
                    .unwrap();
                let range = doc.selections.selections[0].range();
                let start = completion::word_start(
                    doc.buffer.as_ref().unwrap(),
                    doc.selections.selections[0].head,
                )
                .filter(|_| range.is_empty())
                .unwrap_or(range.start);
                let mut item = completion::tests::payload(label);
                item.insert = text.into();
                item.snippet = snippet;
                item.filter_text = doc
                    .buffer
                    .as_ref()
                    .unwrap()
                    .slice(start..doc.selections.selections[0].head)
                    .unwrap()
                    .to_string();
                completion::tests::showing(doc, vec![item], start);
                let version = doc.version;
                let list = doc.completion.showing.as_mut().unwrap();
                assert!(list.apply_ranked(list.rank(|| false).unwrap()));
                if let Some(case) = case {
                    if let Some(main) = &case.main {
                        list.ranges = vec![ItemRanges {
                            version,
                            main: MainEdit::Range(main.clone()),
                            additional: Additional::Valid(vec![]),
                        }]
                        .into();
                    }
                    if let Some(at) = case.import {
                        let identity = AcceptItem::from_list(list, 0).unwrap().identity;
                        list.resolve.insert(
                            0,
                            ResolveState::Resolved(ResolvedAnswer {
                                version,
                                identity,
                                text: None,
                                detail: None,
                                documentation: None,
                                edit_text: None,
                                edit_range: None,
                                additional: Additional::Valid(vec![(at..at, IMPORT.into())]),
                            }),
                        );
                    }
                }
                cx.notify();
            });
        });
    }

    /// Runs one row and returns the invariant violations it found.
    fn run(cx: &mut TestAppContext, case: &Case, key: &str) -> Result<String, String> {
        let (_temp, owner, mut v) = setup(cx, case.doc);
        owner.update(&mut v, |view, _| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            if case.tsx {
                doc.path = doc.path.with_extension("tsx");
            }
            doc.selections = SelectionSet::caret(case.caret);
        });
        show(&owner, &mut v, None, "f", case.outer, true);
        v.simulate_keystrokes("tab");
        if !active(&owner, &v) {
            return Err("the outer session did not start".into());
        }
        match case.prep {
            Prep::Selected => {}
            Prep::Type(t) => v.simulate_keystrokes(t),
            Prep::TabType(t) => {
                v.simulate_keystrokes("tab");
                v.simulate_keystrokes(t);
            }
            Prep::TypeSkipEmpty(t, to) => {
                v.simulate_keystrokes(t);
                owner.update(&mut v, |view, _| {
                    let doc = view
                        .documents
                        .get_mut(view.documents.active.unwrap())
                        .unwrap();
                    doc.selections.selections[1] = Selection::caret(to);
                });
            }
        }
        let (before_stops, before_cur) = owner.read_with(&v, |view, _| {
            let doc = view.documents.active().unwrap();
            let s = doc.snippet.as_ref().expect("outer alive before the accept");
            assert!(
                s.mirror_complete(&doc.selections),
                "{}: prep broke mirrors",
                case.name
            );
            (s.stops.len(), s.current)
        });
        show(
            &owner,
            &mut v,
            Some(case),
            case.label,
            &case.inner,
            case.snippet,
        );
        v.simulate_keystrokes(key);
        v.run_until_parked();
        let (text, after, session) = owner.read_with(&v, |view, _| {
            let doc = view.documents.active().unwrap();
            (
                doc.buffer.as_ref().unwrap().serialize(),
                doc.selections.clone(),
                doc.snippet.as_ref().map(|s| {
                    (
                        s.stops.clone(),
                        s.current,
                        s.mirror_complete(&doc.selections),
                    )
                }),
            )
        });
        let got = doc_order(&after);
        let observed = format!(
            "text={text:?} after={got:?} session={:?}",
            session.as_ref().map(|(s, c, mc)| (s.len(), *c, *mc))
        );
        let mut errors = Vec::new();
        if text != case.text {
            errors.push(format!("text {text:?}, expected {:?}", case.text));
        }
        let inner_stops = if case.snippet {
            crate::state::snippet::parse(&case.inner).stops.len()
        } else {
            0
        };
        match (&case.expect, &session) {
            (_, None) => errors.push("no session after the accept".into()),
            (_, Some((_, _, false))) => errors.push("session is not mirror-complete".into()),
            (Expect::Inner, Some((stops, current, _))) => {
                if stops.len() != inner_stops || *current != 0 {
                    errors.push(format!(
                        "expected the inner session ({inner_stops} stops at 0), got {} stops at {current}",
                        stops.len()
                    ));
                }
                let mut first = stops[0].clone();
                first.sort_by_key(|r| (r.start, r.end));
                if got != first {
                    errors.push(format!(
                        "selections {got:?} are not the inner first stop {first:?}"
                    ));
                }
            }
            (
                Expect::Outer {
                    after: expected,
                    stops: count,
                },
                Some((stops, current, _)),
            ) => {
                if stops.len() != *count || *current != before_cur {
                    errors.push(format!(
                        "expected the outer session ({count} stops at {before_cur}, {before_stops} before), got {} stops at {current}",
                        stops.len()
                    ));
                }
                if &got != expected {
                    errors.push(format!("selections {got:?}, expected {expected:?}"));
                }
                if let Some(ranges) = &case.active_after
                    && &stops[*current] != ranges
                {
                    errors.push(format!(
                        "active ranges {:?}, expected {ranges:?}",
                        stops[*current]
                    ));
                }
            }
        }
        let mut tab = String::from("-");
        if errors.is_empty()
            && let Some((stops, current, _)) = &session
            && current + 1 < stops.len()
        {
            let mut next = stops[current + 1].clone();
            next.sort_by_key(|r| (r.start, r.end));
            v.simulate_keystrokes("tab");
            let after_tab = owner.read_with(&v, |view, _| {
                doc_order(&view.documents.active().unwrap().selections)
            });
            tab = format!("{after_tab:?}");
            if after_tab != next {
                errors.push(format!(
                    "Tab selected {after_tab:?}, expected the next stop {next:?}"
                ));
            }
        }
        if errors.is_empty() {
            Ok(format!("{observed} tab={tab}"))
        } else {
            Err(format!("{} | {observed}", errors.join("; ")))
        }
    }

    fn cases() -> Vec<Case> {
        let o1 = "f(${1:a}, ${2:b})$0";
        let o2 = "f(${1:a}, $1, ${2:b})$0";
        let o3 = "f(${1:a}, ${2:b}); g($1)$0";
        let oe = "f($1, $1, ${2:b})$0";
        let on = "f(${1:a${2:c}}, ${3:b})$0";
        let ow = "f${1:a}, ${2:b}$0";
        let ot = "<${1:a} ${2:b} />$0";
        let over2 = format!("${{1:x}}{}$0", "$1".repeat(500));
        let over1 = format!("${{1:x}}{}$0", "$1".repeat(1000));
        let x501 = "x".repeat(501);
        let x1001 = "x".repeat(1001);
        let out = |after: Vec<Range<usize>>| Expect::Outer { after, stops: 3 };
        let c = |name, outer, prep, inner: &str, snippet, text: &str, expect| Case {
            name,
            doc: b"",
            caret: 0,
            outer,
            prep,
            label: "x",
            inner: inner.into(),
            snippet,
            tsx: false,
            import: None,
            main: None,
            active_after: None,
            text: text.into(),
            expect,
        };
        use Prep::*;
        let mut cases = vec![
            c(
                "01 1m-sel plain",
                o1,
                Selected,
                "alpha",
                false,
                "f(alpha, b)",
                out(vec![7..7]),
            ),
            c(
                "02 1m-sel no-stop g()",
                o1,
                Selected,
                "g()",
                true,
                "f(g(), b)",
                out(vec![5..5]),
            ),
            c(
                "03 1m-sel $0-only",
                o1,
                Selected,
                "g($0)",
                true,
                "f(g(), b)",
                out(vec![4..4]),
            ),
            c(
                "04 1m-sel repeated $0",
                o1,
                Selected,
                "g($0, $0)",
                true,
                "f(g(, ), b)",
                out(vec![4..4]),
            ),
            c(
                "05 1m-sel repeated inner placeholder",
                o1,
                Selected,
                "now(${1:v}, $1)$0",
                true,
                "f(now(v, v), b)",
                Expect::Inner,
            ),
            c(
                "06 1m-sel nested inner",
                o1,
                Selected,
                "g(${1:p ${2:q}})$0",
                true,
                "f(g(p q), b)",
                Expect::Inner,
            ),
            c(
                "07 1m-sel inner multi-stop",
                o1,
                Selected,
                "g(${1:c}, ${2:d})$0",
                true,
                "f(g(c, d), b)",
                Expect::Inner,
            ),
            c(
                "08 1m-sel over-cap",
                o1,
                Selected,
                &over1,
                true,
                &format!("f({x1001}, b)"),
                out(vec![1003..1003]),
            ),
            c(
                "09 1m-sel first stop merges",
                o1,
                Selected,
                "g($1$1, ${2:y})$0",
                true,
                "f(g(, y), b)",
                out(vec![8..8]),
            ),
            c(
                "10 1m-sel merges to two",
                o1,
                Selected,
                "g($1$1, $1)$0",
                true,
                "f(g(, ), b)",
                out(vec![7..7]),
            ),
            c(
                "11 1m-sel $0 inside a placeholder",
                o1,
                Selected,
                "g(${1:x$0y})",
                true,
                "f(g(xy), b)",
                Expect::Inner,
            ),
            c(
                "12 1m-typed plain",
                o1,
                Type("x"),
                "xval",
                false,
                "f(xval, b)",
                out(vec![6..6]),
            ),
            c(
                "13 1m-typed repeated $0",
                o1,
                Type("x"),
                "g($0, $0)",
                true,
                "f(g(, ), b)",
                out(vec![4..4]),
            ),
            c(
                "14 2m-typed plain",
                o2,
                Type("x"),
                "xval",
                false,
                "f(xval, xval, b)",
                out(vec![6..6, 12..12]),
            ),
            c(
                "15 2m-typed no-stop",
                o2,
                Type("x"),
                "g()",
                true,
                "f(g(), g(), b)",
                out(vec![5..5, 10..10]),
            ),
            c(
                "16 2m-typed $0-only",
                o2,
                Type("x"),
                "g($0)",
                true,
                "f(g(), g(), b)",
                out(vec![4..4, 9..9]),
            ),
            c(
                "17 2m-typed repeated $0",
                o2,
                Type("x"),
                "g($0, $0)",
                true,
                "f(g(, ), g(, ), b)",
                out(vec![4..4, 11..11]),
            ),
            c(
                "18 2m-typed repeated inner placeholder",
                o2,
                Type("x"),
                "now(${1:v}, $1)$0",
                true,
                "f(now(v, v), now(v, v), b)",
                Expect::Inner,
            ),
            c(
                "19 2m-typed nested",
                o2,
                Type("x"),
                "g(${1:p ${2:q}})$0",
                true,
                "f(g(p q), g(p q), b)",
                Expect::Inner,
            ),
            c(
                "20 2m-typed multi-stop",
                o2,
                Type("x"),
                "g(${1:c}, ${2:d})$0",
                true,
                "f(g(c, d), g(c, d), b)",
                Expect::Inner,
            ),
            c(
                "21 2m-typed over-cap",
                o2,
                Type("x"),
                &over2,
                true,
                &format!("f({x501}, {x501}, b)"),
                out(vec![503..503, 1006..1006]),
            ),
            c(
                "22 2m-typed first stop merges",
                o2,
                Type("x"),
                "g($1$1, ${2:y})$0",
                true,
                "f(g(, y), g(, y), b)",
                out(vec![8..8, 16..16]),
            ),
            c(
                "23 2m-typed merges to two",
                o2,
                Type("x"),
                "g($1$1, $1)$0",
                true,
                "f(g(, ), g(, ), b)",
                out(vec![7..7, 14..14]),
            ),
            c(
                "24 skip non-empty plain",
                o3,
                Selected,
                "alpha",
                false,
                "f(alpha, b); g(a)",
                out(vec![7..7, 15..16]),
            ),
            c(
                "25 skip non-empty repeated inner placeholder",
                o3,
                Selected,
                "now(${1:value}, $1)$0",
                true,
                "f(now(value, value), b); g(a)",
                out(vec![19..19, 27..28]),
            ),
            c(
                "26 skip non-empty repeated $0",
                o3,
                Selected,
                "g($0, $0)",
                true,
                "f(g(, ), b); g(a)",
                out(vec![4..4, 15..16]),
            ),
            c(
                "27 skip non-empty multi-stop",
                o3,
                Selected,
                "g(${1:c}, ${2:d})$0",
                true,
                "f(g(c, d), b); g(a)",
                out(vec![9..9, 17..18]),
            ),
            c(
                "28 skip non-empty nested",
                o3,
                Selected,
                "g(${1:p ${2:q}})$0",
                true,
                "f(g(p q), b); g(a)",
                out(vec![8..8, 16..17]),
            ),
            c(
                "29 skip non-empty over-cap",
                o3,
                Selected,
                &over1,
                true,
                &format!("f({x1001}, b); g(a)"),
                out(vec![1003..1003, 1011..1012]),
            ),
            c(
                "30 skip empty repeated inner placeholder",
                o3,
                TypeSkipEmpty("x", 11),
                "now(${1:v}, $1)$0",
                true,
                "f(now(v, v), b); g(x)",
                out(vec![11..11, 19..19]),
            ),
            c(
                "31 skip empty repeated $0",
                o3,
                TypeSkipEmpty("x", 11),
                "g($0, $0)",
                true,
                "f(g(, ), b); g(x)",
                out(vec![4..4, 15..15]),
            ),
            c(
                "32 skip empty plain",
                o3,
                TypeSkipEmpty("x", 11),
                "xval",
                false,
                "f(xval, b); g(x)",
                out(vec![6..6, 14..14]),
            ),
            c(
                "33 empty mirrors $0-only",
                oe,
                Type(""),
                "g($0)",
                true,
                "f(g(), g(), b)",
                out(vec![4..4, 9..9]),
            ),
            c(
                "34 empty mirrors repeated inner placeholder",
                oe,
                Type(""),
                "now(${1:v}, $1)$0",
                true,
                "f(now(v, v), now(v, v), b)",
                Expect::Inner,
            ),
            c(
                "35 outer nested stop replaced",
                on,
                Selected,
                "alpha",
                false,
                "f(alpha, b)",
                out(vec![7..7]),
            ),
            c(
                "36 current stop > 0, repeated $0",
                o1,
                TabType("x"),
                "g($0, $0)",
                true,
                "f(a, g(, ))",
                out(vec![7..7]),
            ),
            c(
                "37 word starts left of the mirror",
                ow,
                Type("x"),
                "fxval",
                false,
                "fxval, b",
                out(vec![5..5]),
            ),
        ];
        let jsx = |name, prep| Case {
            name,
            doc: b"",
            caret: 0,
            outer: ot,
            prep,
            label: "Comp",
            inner: "Comp(${1:p})$0".into(),
            snippet: true,
            tsx: true,
            import: None,
            main: None,
            active_after: None,
            text: "<Comp b />".into(),
            expect: out(vec![5..5]),
        };
        cases.push(jsx("38 JSX tag name, selected", Selected));
        cases.push(jsx("39 JSX tag name, typed", Type("C")));
        // Additional edits above and below the session, and the edges a
        // main edit can cross. The session sits on line 1 of "\n\n".
        let i = |name, outer, prep, inner: &str, snippet, at, text: String, expect| Case {
            name,
            doc: b"\n\n",
            caret: 1,
            outer,
            prep,
            label: "x",
            inner: inner.into(),
            snippet,
            tsx: false,
            import: Some(at),
            main: None,
            active_after: None,
            text,
            expect,
        };
        cases.extend([
            i(
                "40 import above, $0-only",
                o2,
                Type("x"),
                "xval($0)",
                true,
                0,
                format!("{IMPORT}\nf(xval(), xval(), b)\n"),
                out(vec![36..36, 44..44]),
            ),
            i(
                "41 import below, $0-only",
                o2,
                Type("x"),
                "xval($0)",
                true,
                12,
                format!("\nf(xval(), xval(), b)\n{IMPORT}"),
                out(vec![8..8, 16..16]),
            ),
            i(
                "42 import above, new session",
                o2,
                Type("x"),
                "xval(${1:v})$0",
                true,
                0,
                format!("{IMPORT}\nf(xval(v), xval(v), b)\n"),
                Expect::Inner,
            ),
            i(
                "43 import below, new session",
                o2,
                Type("x"),
                "xval(${1:v})$0",
                true,
                12,
                format!("\nf(xval(v), xval(v), b)\n{IMPORT}"),
                Expect::Inner,
            ),
            i(
                "44 import above, skipped non-empty",
                o3,
                Selected,
                "xval(${1:value}, $1)$0",
                true,
                0,
                format!("{IMPORT}\nf(xval(value, value), b); g(a)\n"),
                out(vec![49..49, 57..58]),
            ),
            i(
                "45 import below, skipped non-empty",
                o3,
                Selected,
                "xval(${1:value}, $1)$0",
                true,
                15,
                format!("\nf(xval(value, value), b); g(a)\n{IMPORT}"),
                out(vec![21..21, 29..30]),
            ),
            i(
                "46 import above, plain item",
                o1,
                Type("x"),
                "xval",
                false,
                0,
                format!("{IMPORT}\nf(xval, b)\n"),
                out(vec![35..35]),
            ),
            i(
                "47 import below, repeated $0",
                o1,
                Type("x"),
                "xval($0, $0)",
                true,
                9,
                format!("\nf(xval(, ), b)\n{IMPORT}"),
                out(vec![8..8]),
            ),
            i(
                "48 import above, current stop > 0",
                o1,
                TabType("x"),
                "xval($0)",
                true,
                0,
                format!("{IMPORT}\nf(a, xval())\n"),
                out(vec![39..39]),
            ),
            i(
                "49 import above, over-cap",
                o1,
                Selected,
                &over1,
                true,
                0,
                format!("{IMPORT}\nf({x1001}, b)\n"),
                out(vec![1032..1032]),
            ),
        ]);
        cases.push(c(
            "50 word left of the mirror, snippet",
            ow,
            Type("x"),
            "fxval($0)",
            true,
            "fxval(), b",
            out(vec![6..6]),
        ));
        let mut server = c(
            "51 server range crosses the mirror end",
            o1,
            Type("x"),
            "xval",
            false,
            "f(xval b)",
            out(vec![6..6]),
        );
        server.main = Some(2..4);
        server.active_after = Some(vec![2..6]);
        cases.push(server);
        let mut server = c(
            "52 server range crosses the mirror start",
            o1,
            Type("x"),
            "(xval",
            false,
            "f(xval, b)",
            out(vec![6..6]),
        );
        server.main = Some(1..3);
        server.active_after = Some(vec![1..6]);
        cases.push(server);
        let mut edge = i(
            "53 import at the start of a mirror",
            "${1:ax}, ${2:b}$0",
            Selected,
            "xval",
            false,
            1,
            format!("\n{IMPORT}axval, b\n"),
            out(vec![34..34]),
        );
        edge.main = Some(2..3);
        edge.active_after = Some(vec![29..34]);
        cases.push(edge);

        for (name, at, caret, mirror, text) in [
            (
                "54 import at the end of a skipped mirror",
                13,
                15,
                14..15,
                format!("\nf(xval b); g(x{IMPORT})\n"),
            ),
            (
                "55 import at the start of a skipped mirror",
                12,
                42,
                42..43,
                format!("\nf(xval b); g({IMPORT}x)\n"),
            ),
        ] {
            let mut edge = i(
                name,
                o3,
                TypeSkipEmpty("x", at),
                "xval",
                false,
                at,
                text,
                out(vec![7..7, caret..caret]),
            );
            edge.main = Some(3..5);
            edge.active_after = Some(vec![3..7, mirror]);
            cases.push(edge);
        }
        cases
    }

    fn table(cx: &mut TestAppContext, key: &str) {
        let mut failures = Vec::new();
        for case in cases() {
            match run(cx, &case, key) {
                Ok(observed) => eprintln!("ROW PASS | {key} | {} | {observed}", case.name),
                Err(error) => {
                    eprintln!("ROW FAIL | {key} | {} | {error}", case.name);
                    failures.push(case.name);
                }
            }
        }
        assert!(
            failures.is_empty(),
            "{key}: {} rows break the nesting invariant: {failures:#?}",
            failures.len()
        );
    }

    #[gpui::test]
    fn every_accept_shape_keeps_the_nesting_invariant_on_tab(cx: &mut TestAppContext) {
        table(cx, "tab");
    }

    #[gpui::test]
    fn every_accept_shape_keeps_the_nesting_invariant_on_enter(cx: &mut TestAppContext) {
        table(cx, "enter");
    }
}
