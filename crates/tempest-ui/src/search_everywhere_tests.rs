use crate::{
    actions::SearchEverywhere,
    foundation::Foundation,
    state::{
        actions::ActionId,
        lsp::{Event, tests::ReferencePeer},
        search_everywhere::{Answer, Model, Row, SourceState, Tab},
    },
};
use gpui::{
    Context, Entity, EntityInputHandler, Modifiers, TestAppContext, VisualTestContext, Window,
    prelude::*,
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tempest_lsp::lifecycle::{ServerId, State};
use tempest_text::Buffer;

struct Workbench {
    _temp: tempfile::TempDir,
    root: PathBuf,
    owner: Entity<Foundation>,
    visual: VisualTestContext,
}

impl Workbench {
    fn new(cx: &mut TestAppContext) -> Self {
        cx.executor().allow_parking();
        let (temp, owner, visual) =
            crate::input::tests::setup(cx, "const origin = 1;\n// tiếng\n".as_bytes());
        let root = temp.path().canonicalize().unwrap();
        let mut work = Self {
            _temp: temp,
            root: root.clone(),
            owner,
            visual,
        };
        work.until(|w| w.read(|view| view.documents.active().is_some()));
        work.update(|view, window, cx| {
            view.project_root = Some(root);
            view.lsp_environment.path.clear();
            window.activate_window();
            view.focus_editor(window, cx);
            cx.notify();
        });
        work
    }

    fn open(&mut self) {
        self.visual.update(|window, cx| {
            window.dispatch_action(Box::new(SearchEverywhere), cx);
        });
        self.visual.run_until_parked();
        assert!(self.read(|v| v.everywhere().is_some()));
    }

    fn read<R>(&self, f: impl FnOnce(&Foundation) -> R) -> R {
        self.owner.read_with(&self.visual, |view, _| f(view))
    }

    fn update<R>(
        &mut self,
        f: impl FnOnce(&mut Foundation, &mut Window, &mut Context<Foundation>) -> R,
    ) -> R {
        self.visual
            .update(|window, cx| self.owner.update(cx, |view, cx| f(view, window, cx)))
    }

    fn model<R>(&self, f: impl FnOnce(&Model) -> R) -> R {
        self.read(|view| f(&view.everywhere().unwrap().model))
    }

    fn select(&mut self, wanted: impl Fn(Row) -> bool) {
        self.update(|view, _, _| {
            let model = &mut view.everywhere_mut().unwrap().model;
            model.selected = Some(model.rows.iter().copied().position(wanted).unwrap());
        });
    }

    #[track_caller]
    fn until(&mut self, mut condition: impl FnMut(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            self.visual
                .executor()
                .advance_clock(Duration::from_millis(32));
            self.visual.run_until_parked();
            if condition(self) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "Search Everywhere did not settle"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn keys(&mut self, keys: &str) {
        self.visual.simulate_keystrokes(keys);
        self.visual.run_until_parked();
    }

    fn dispatch_queued_action(&mut self) {
        self.visual.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(window.simulate_next_frame(cx) > 0);
        });
        self.visual.run_until_parked();
    }

    fn tap_shift(&mut self) {
        tap_shift(&mut self.visual);
    }

    fn letter(&mut self, key_char: &str, modifiers: Modifiers) {
        let key = key_char.to_ascii_lowercase();
        self.visual.update(|window, cx| {
            window.dispatch_keystroke(
                gpui::Keystroke {
                    key,
                    key_char: Some(key_char.into()),
                    modifiers,
                },
                cx,
            );
        });
        self.visual.run_until_parked();
    }

    fn query(&mut self, text: &str) {
        self.keys("cmd-a");
        self.visual.simulate_input(text);
        self.until(|w| w.model(|model| model.query == text));
    }

    fn mark(&mut self) {
        self.update(|view, window, cx| {
            view.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
            let range = view.marked_text_range(window, cx).unwrap();
            assert_eq!(range.end - range.start, "tiếng".encode_utf16().count());
        });
        self.visual.run_until_parked();
    }

    fn query_input(&self) -> (String, String, bool) {
        self.read(|view| {
            let input = view.line_input.as_ref().unwrap();
            (
                input.text(),
                input.buffer.serialize(),
                input.composition().is_some(),
            )
        })
    }

    fn write(&self, file: &str, text: &str) {
        std::fs::write(self.root.join(file), text).unwrap();
    }

    fn connect(&mut self) -> ReferencePeer {
        let (peer, session) = ReferencePeer::start_with_capabilities(
            Buffer::new(""),
            json!({"workspaceSymbolProvider":true}),
        );
        let connection = peer.connection.clone();
        self.update(|view, _, cx| {
            view.lsp_session = Some(session);
            view.receive_language_event(
                view.lsp_epoch,
                Event::State {
                    server: ServerId(1),
                    state: State::Ready {
                        encoding: connection.encoding,
                        generation: connection.generation,
                    },
                    connection: Some(connection),
                },
                cx,
            );
        });
        peer
    }

    fn message(&mut self, peer: &ReferencePeer, method: &str) -> Value {
        let mut found = None;
        self.until(|_| {
            found = peer
                .messages
                .try_iter()
                .find(|message| message["method"] == method);
            found.is_some()
        });
        found.unwrap()
    }

    fn answer_symbols(&self, peer: &ReferencePeer, id: &Value) {
        let uri = tempest_lsp::sync::path_to_uri(&self.root.join("a.ts")).unwrap();
        let hit = |name, kind| {
            json!({
                "name": name,
                "kind": kind,
                "location": {"uri": uri, "range": {
                    "start": {"line": 1, "character": 3}, "end": {"line": 1, "character": 4}
                }}
            })
        };
        peer.replies
            .send(json!({"jsonrpc":"2.0","id":id,"result": [
                hit("SearchClass", 5), hit("searchFn", 12), hit("SearchInterface", 11),
            ]}))
            .unwrap();
    }
}

#[gpui::test]
fn the_action_opens_the_popup_on_all_with_recent_files(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.keys("cmd-shift-p");
    work.visual.simulate_input("Search Everywhere");
    work.keys("enter");
    work.dispatch_queued_action();
    work.until(|w| w.read(|v| v.everywhere().is_some()));
    work.model(|model| {
        assert_eq!(model.tab, Tab::All);
        assert_eq!(
            model.rows,
            [
                Row::Heading(Tab::Files),
                Row::Result {
                    source: Tab::Files,
                    index: 0
                }
            ]
        );
        assert_eq!(
            model.file_rows().unwrap().index.paths,
            [PathBuf::from("a.ts")]
        );
    });
}

#[gpui::test]
fn typing_fills_files_actions_and_text_on_all_in_tab_order(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.write("search.ts", "const search = 1;");
    let peer = work.connect();
    work.open();
    work.query("search");
    let request = work.message(&peer, "workspace/symbol");
    assert_eq!(request["params"]["query"], "search");
    work.answer_symbols(&peer, &request["id"]);
    work.until(|w| {
        w.model(|m| {
            m.files.ready().is_some() && m.symbols.ready().is_some() && m.text.ready().is_some()
        })
    });
    work.model(|model| {
        assert_eq!(
            model
                .rows
                .iter()
                .filter_map(|row| match row {
                    Row::Heading(tab) => Some(*tab),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            Tab::ORDER[1..]
        );
        assert_eq!(
            model.text.ready().unwrap().rows[0].path.as_path(),
            std::path::Path::new("search.ts")
        );
        let files = model.files.ready().unwrap();
        assert_eq!(
            files.index.paths[files.ranked.filtered[0].index],
            PathBuf::from("search.ts")
        );
        assert!(
            model
                .actions
                .ranked
                .filtered
                .iter()
                .any(|hit| model.actions.ids[hit.index] == ActionId::SearchEverywhere)
        );
    });
}

#[gpui::test]
fn symbols_and_classes_come_from_one_workspace_symbol_request(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let peer = work.connect();
    work.open();
    work.keys("tab");
    work.query("search");
    let request = work.message(&peer, "workspace/symbol");
    work.answer_symbols(&peer, &request["id"]);
    work.until(|w| w.model(|m| m.symbols.ready().is_some()));
    work.model(|m| {
        assert_eq!(
            m.rows,
            [
                Row::Result {
                    source: Tab::Classes,
                    index: 0
                },
                Row::Result {
                    source: Tab::Classes,
                    index: 2
                },
            ]
        )
    });
    work.keys("tab tab");
    work.model(|m| {
        assert_eq!(m.tab, Tab::Symbols);
        assert_eq!(
            m.rows,
            (0..3)
                .map(|index| Row::Result {
                    source: Tab::Symbols,
                    index
                })
                .collect::<Vec<_>>()
        );
    });
    work.visual.executor().advance_clock(Duration::from_secs(1));
    work.visual.run_until_parked();
    assert!(
        peer.messages
            .try_iter()
            .all(|message| message["method"] != "workspace/symbol")
    );
    work.keys("down enter");
    work.until(|w| {
        w.read(|v| {
            v.popup.is_none() && v.documents.active().unwrap().selections.selections[0].head == 21
        })
    });
}

#[gpui::test]
fn visual_review_symbol_paths_are_relative_to_a_symlinked_project(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let links = tempfile::tempdir().unwrap();
    let alias = links.path().join("projects");
    std::os::unix::fs::symlink(work.root.parent().unwrap(), &alias).unwrap();
    let opened = alias.join(work.root.file_name().unwrap());
    work.update(|view, _, cx| view.open_project(opened, cx));
    let peer = work.connect();
    work.open();
    work.keys("tab");
    work.query("search");
    let request = work.message(&peer, "workspace/symbol");
    work.answer_symbols(&peer, &request["id"]);
    work.until(|w| w.model(|m| m.symbols.ready().is_some()));

    work.model(|m| {
        assert_eq!(m.tab, Tab::Classes);
        assert_eq!(m.symbols.ready().unwrap()[0].secondary, "a.ts:2");
    });
    work.keys("tab tab");
    work.model(|m| {
        assert_eq!(m.tab, Tab::Symbols);
        assert_eq!(m.symbols.ready().unwrap()[1].secondary, "a.ts:2");
    });
}

#[gpui::test]
fn symbol_tabs_say_they_need_a_server_when_none_is_connected(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.open();
    work.keys("tab");
    for tab in [Tab::Classes, Tab::Symbols] {
        work.model(|model| {
            assert_eq!(
                model.rows,
                [Row::State(tab, "Needs a running language server")]
            )
        });
        work.keys("tab tab");
    }
}

#[gpui::test]
fn tab_and_shift_tab_switch_tabs_and_ctrl_tab_does_not(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.open();
    for tab in Tab::ORDER.into_iter().cycle().skip(1).take(6) {
        work.keys("tab");
        work.model(|model| assert_eq!(model.tab, tab));
    }
    work.keys("shift-tab ctrl-tab");
    work.model(|model| assert_eq!(model.tab, Tab::Text));
    work.keys("escape");
    assert!(work.read(|view| view.popup.is_none()));
}

#[gpui::test]
fn enter_on_a_file_opens_it_and_quick_open_keeps_the_cached_index(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.write("target.ts", "const target = 1;");
    work.keys("cmd-p");
    work.until(|w| w.read(|v| v.quick_open_index.is_some()));
    let index = work.read(|v| v.quick_open_index.clone().unwrap());
    work.keys("escape");
    work.open();
    work.keys("tab tab");
    work.query("target");
    work.until(|w| w.model(|m| m.files.ready().is_some()));
    work.model(|model| assert!(Arc::ptr_eq(&model.file_rows().unwrap().index, &index)));
    work.keys("enter");
    work.until(|w| {
        w.read(|view| {
            view.popup.is_none() && view.documents.active().unwrap().path.ends_with("target.ts")
        })
    });
}

#[gpui::test]
fn enter_on_an_action_runs_it_after_the_popup_closes(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.open();
    work.keys("shift-tab shift-tab");
    work.query("go to line");
    work.model(|model| {
        assert_eq!(model.tab, Tab::Actions);
        let hit = &model.actions.ranked.filtered[model.selected.unwrap()];
        assert_eq!(model.actions.ids[hit.index], ActionId::GoToLine);
    });
    work.keys("enter");
    work.dispatch_queued_action();
    work.until(|w| {
        w.read(|v| {
            v.popup.as_ref().is_some_and(|p| {
                p.everywhere.is_none() && p.state.mode == crate::state::popup::Mode::InputOnly
            })
        })
    });
}

#[gpui::test]
fn text_on_all_waits_for_three_characters_then_more_opens_the_full_text_tab(
    cx: &mut TestAppContext,
) {
    let mut work = Workbench::new(cx);
    work.write("hits.ts", &"// needle\n".repeat(220));
    work.open();
    work.query("ne");
    work.model(|m| assert!(matches!(m.text, SourceState::Idle)));
    work.query("nee");
    work.until(|w| w.model(|m| m.text.ready().is_some()));
    work.model(|m| {
        assert_eq!(m.text.ready().unwrap().rows.len(), 6);
        assert_eq!(
            m.rows
                .iter()
                .filter(|row| matches!(
                    row,
                    Row::Result {
                        source: Tab::Text,
                        ..
                    }
                ))
                .count(),
            5
        );
    });
    work.select(|row| row == Row::More(Tab::Text));
    work.keys("enter");
    work.until(|w| w.model(|m| m.tab == Tab::Text && m.rows.len() == 200));
    work.model(|m| assert_eq!(m.query, "nee"));
    work.keys("enter");
    work.until(|w| {
        w.read(|v| {
            let doc = v.documents.active().unwrap();
            v.popup.is_none()
                && doc.path.ends_with("hits.ts")
                && doc.selections.selections[0].range() == (3..6)
        })
    });
}

#[gpui::test]
fn unsaved_text_in_an_open_buffer_is_found_on_the_text_tab(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.visual.simulate_input("overlayOnly ");
    work.open();
    work.keys("shift-tab");
    work.query("overlayOnly");
    work.until(|w| w.model(|m| m.text.ready().is_some()));
    work.model(|m| {
        let hits = &m.text.ready().unwrap().rows;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path.as_path(), std::path::Path::new("a.ts"));
        assert_eq!(hits[0].matched.matched, "overlayOnly");
    });
    assert!(
        !std::fs::read_to_string(work.root.join("a.ts"))
            .unwrap()
            .contains("overlayOnly")
    );
}

#[gpui::test]
fn an_older_query_and_a_closed_popup_cancel_workspace_requests(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let peer = work.connect();
    work.open();
    work.keys("tab");
    work.query("first");
    let first = work.message(&peer, "workspace/symbol");
    let generation = work.model(|m| m.generation);
    work.query("second");
    let cancelled = work.message(&peer, "$/cancelRequest");
    assert_eq!(cancelled["params"]["id"], first["id"]);
    work.update(|view, _, cx| {
        view.apply_everywhere_answer(
            view.popup_generation,
            generation,
            Answer::Symbols(SourceState::Unavailable("stale")),
            cx,
        );
    });
    work.model(|m| {
        assert!(
            !m.rows
                .iter()
                .any(|row| matches!(row, Row::State(_, "stale")))
        )
    });
    work.answer_symbols(&peer, &first["id"]);
    let second = work.message(&peer, "workspace/symbol");
    assert_eq!(second["params"]["query"], "second");
    work.keys("escape");
    let cancelled = work.message(&peer, "$/cancelRequest");
    assert_eq!(cancelled["params"]["id"], second["id"]);
}

#[gpui::test]
fn the_search_everywhere_query_marks_telex_text_and_searches_the_visible_text(
    cx: &mut TestAppContext,
) {
    let mut work = Workbench::new(cx);
    work.open();
    work.keys("shift-tab");
    work.mark();
    assert_eq!(work.query_input(), ("tiếng".into(), String::new(), true));
    work.until(|w| w.model(|m| m.text.ready().is_some()));
    work.model(|m| assert_eq!(m.text.ready().unwrap().rows[0].matched.matched, "tiếng"));
}

#[gpui::test]
fn enter_while_composing_in_the_search_everywhere_query_commits_the_mark_and_accepts_nothing(
    cx: &mut TestAppContext,
) {
    let mut work = Workbench::new(cx);
    work.write("tiếng.ts", "const tiếng = 1;");
    work.open();
    work.keys("tab tab");
    work.mark();
    work.until(|w| w.model(|m| m.file_rows().is_some()));
    work.model(|m| assert!(m.selected.is_some()));
    work.keys("enter");
    assert_eq!(work.query_input(), ("tiếng".into(), "tiếng".into(), false));
    work.model(|m| assert_eq!(m.tab, Tab::Files));
    assert!(work.read(|v| v.documents.active().unwrap().path.ends_with("a.ts")));
}

#[gpui::test]
fn escape_while_composing_in_the_search_everywhere_query_cancels_the_mark_and_keeps_the_popup_open(
    cx: &mut TestAppContext,
) {
    let mut work = Workbench::new(cx);
    work.open();
    work.query("pre");
    work.mark();
    work.keys("escape");
    assert_eq!(work.query_input(), ("pre".into(), "pre".into(), false));
    work.model(|m| assert_eq!(m.query, "pre"));
    work.keys("escape");
    assert!(work.read(|v| v.popup.is_none()));
}

#[gpui::test]
fn tab_while_composing_in_the_search_everywhere_query_commits_the_mark_and_does_not_switch_tabs(
    cx: &mut TestAppContext,
) {
    let mut work = Workbench::new(cx);
    work.open();
    work.mark();
    work.keys("tab");
    assert_eq!(work.query_input(), ("tiếng".into(), "tiếng".into(), false));
    work.model(|m| assert_eq!(m.tab, Tab::All));
    work.keys("tab");
    work.model(|m| assert_eq!(m.tab, Tab::Classes));
}

#[gpui::test]
fn the_candidate_window_sits_under_the_search_everywhere_query(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.open();
    work.mark();
    let row = work.visual.debug_bounds("picker-input").unwrap();
    work.update(|view, window, cx| {
        let range = view.marked_text_range(window, cx).unwrap();
        let bounds = view.input.line_bounds.unwrap();
        let candidate = view.bounds_for_range(range, bounds, window, cx).unwrap();
        assert!(candidate.origin.x >= row.origin.x && candidate.right() <= row.right());
        assert!(candidate.origin.y >= row.origin.y && candidate.bottom() <= row.bottom());
        assert!(candidate.size.width > gpui::Pixels::ZERO);
    });
}

fn shift() -> Modifiers {
    Modifiers {
        shift: true,
        ..Modifiers::none()
    }
}

fn tap_shift(visual: &mut VisualTestContext) {
    visual.simulate_modifiers_change(shift());
    visual.simulate_modifiers_change(Modifiers::none());
}

#[gpui::test]
fn two_shift_taps_open_search_everywhere(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.tap_shift();
    assert!(work.read(|v| v.popup.is_none()));
    work.tap_shift();
    work.model(|model| assert_eq!(model.tab, Tab::All));
}

#[gpui::test]
fn shift_held_for_a_capital_letter_types_it_and_opens_nothing(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.visual.simulate_modifiers_change(shift());
    work.letter("A", shift());
    work.visual.simulate_modifiers_change(Modifiers::none());
    work.tap_shift();
    assert!(work.read(|v| v.popup.is_none()));
    assert!(
        crate::input::tests::state(&work.owner, &work.visual)
            .0
            .starts_with('A')
    );
}

#[gpui::test]
fn one_shift_tap_then_a_letter_types_the_letter(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.tap_shift();
    work.letter("x", Modifiers::none());
    assert!(work.read(|v| v.popup.is_none()));
    assert!(
        crate::input::tests::state(&work.owner, &work.visual)
            .0
            .starts_with('x')
    );
    work.tap_shift();
    assert!(work.read(|v| v.popup.is_none()));
}

#[gpui::test]
fn two_shift_taps_more_than_a_second_apart_open_nothing(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.tap_shift();
    work.visual
        .executor()
        .advance_clock(Duration::from_millis(1001));
    work.visual.run_until_parked();
    work.tap_shift();
    assert!(work.read(|v| v.popup.is_none()));
}

#[gpui::test]
fn shift_with_another_modifier_does_not_count_as_a_tap(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.visual.simulate_modifiers_change(shift());
    work.visual.simulate_modifiers_change(Modifiers {
        alt: true,
        ..shift()
    });
    work.visual.simulate_modifiers_change(shift());
    work.visual.simulate_modifiers_change(Modifiers::none());
    work.tap_shift();
    assert!(work.read(|v| v.popup.is_none()));
}

#[gpui::test]
fn double_shift_while_composing_preserves_the_mark(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.mark();
    let before = crate::input::tests::state(&work.owner, &work.visual).0;
    work.tap_shift();
    work.tap_shift();
    assert!(work.read(|view| view.popup.is_none()));
    assert_eq!(
        crate::input::tests::state(&work.owner, &work.visual).0,
        before
    );
    assert_eq!(
        work.read(|view| view.composition().unwrap().text.clone()),
        "tiếng"
    );
}

#[gpui::test]
fn the_everywhere_telex_scene_becomes_ready_with_a_picker_mark(cx: &mut TestAppContext) {
    use crate::state::scenes::SearchScene;
    let mut work = Workbench::new(cx);
    work.update(|view, window, cx| {
        view.advance_search_scene(SearchScene::EverywhereTelex, window, cx);
    });
    assert_eq!(work.query_input(), ("tiếng".into(), String::new(), true));
    assert!(work.read(|view| view.search_scene_ready(SearchScene::EverywhereTelex)));
}

#[gpui::test]
fn double_shift_inside_the_popup_changes_nothing(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.open();
    work.keys("shift-tab");
    work.mark();
    let generation = work.read(|v| v.popup_generation);
    work.tap_shift();
    work.tap_shift();
    assert_eq!(work.read(|v| v.popup_generation), generation);
    work.model(|model| assert_eq!(model.tab, Tab::Text));
    assert_eq!(work.query_input(), ("tiếng".into(), String::new(), true));
}

#[gpui::test]
fn double_shift_in_the_terminal_opens_nothing_and_capitals_reach_the_shell(
    cx: &mut TestAppContext,
) {
    let mut work = Workbench::new(cx);
    let output = work.root.join("received");
    let shell_output = output.clone();
    work.update(|view, _, _| {
        let mut environment = crate::terminal::Environment::from_app(|_| None, None);
        environment.shell = "/bin/sh".into();
        environment.args = vec![
            "-c".into(),
            r#"IFS= read -r line && printf '%s' "$line" > "$1""#.into(),
            "search-test-shell".into(),
            shell_output.into_os_string(),
        ];
        view.terminal_environment = environment;
    });
    work.keys("alt-f12");
    work.until(|w| {
        w.owner.read_with(&w.visual, |v, cx| {
            v.terminal_focused()
                && v.terminal
                    .as_ref()
                    .is_some_and(|panel| !panel.read(cx).sessions.is_empty())
        })
    });
    work.tap_shift();
    work.tap_shift();
    work.visual.simulate_modifiers_change(shift());
    work.letter("A", shift());
    work.visual.simulate_modifiers_change(Modifiers::none());
    work.keys("enter");
    work.until(|_| std::fs::read_to_string(&output).is_ok_and(|text| text == "A"));
    assert!(work.read(|v| v.terminal_focused() && v.popup.is_none()));
}

#[gpui::test]
fn a_pending_double_shift_still_delivers_the_lone_shift_release(cx: &mut TestAppContext) {
    use std::{cell::RefCell, rc::Rc};
    struct ModifierListener {
        shell: Entity<Foundation>,
        shifts: Rc<RefCell<Vec<bool>>>,
    }
    impl gpui::Render for ModifierListener {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
            let shifts = self.shifts.clone();
            gpui::div()
                .size_full()
                .on_modifiers_changed(move |event, _, _| {
                    shifts.borrow_mut().push(event.modifiers.shift);
                })
                .child(self.shell.clone())
        }
    }
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(crate::theme_adapter::ThemeAdapter::new(
            crate::state::theme::Appearance::Dark,
        ));
        crate::theme_adapter::register_fonts(app);
        app.bind_keys(crate::actions::key_bindings(app));
    });
    let shifts = Rc::new(RefCell::new(Vec::new()));
    let window = cx.add_window(|window, cx| {
        let shell = cx.new(|cx| {
            let mut view = Foundation::new(window, cx);
            view.focus_editor(window, cx);
            view
        });
        ModifierListener {
            shell,
            shifts: shifts.clone(),
        }
    });
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    tap_shift(&mut visual);
    visual.update(|window, _| assert!(window.has_pending_keystrokes()));
    assert_eq!(&*shifts.borrow(), &[true, false]);
}

#[gpui::test]
fn a_shift_tap_then_a_shifted_capital_types_it_and_opens_nothing(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.tap_shift();
    work.visual.simulate_modifiers_change(shift());
    work.letter("A", shift());
    work.visual.simulate_modifiers_change(Modifiers::none());
    assert!(work.read(|v| v.popup.is_none()));
    assert!(
        crate::input::tests::state(&work.owner, &work.visual)
            .0
            .starts_with('A')
    );
    work.tap_shift();
    assert!(work.read(|v| v.popup.is_none()));
}

#[gpui::test]
fn one_shift_tap_while_composing_keeps_the_mark_and_opens_nothing(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.mark();
    work.tap_shift();
    assert!(work.read(|v| v.popup.is_none()));
    work.update(|view, window, cx| {
        let range = view.marked_text_range(window, cx).unwrap();
        assert_eq!(range.end - range.start, "tiếng".encode_utf16().count());
    });
}

#[gpui::test]
fn a_shifted_capital_while_composing_then_a_shift_tap_opens_nothing(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.mark();
    work.visual.simulate_modifiers_change(shift());
    work.letter("T", shift());
    work.visual.simulate_modifiers_change(Modifiers::none());
    work.tap_shift();
    assert!(work.read(|v| v.popup.is_none()));
}

#[gpui::test]
fn shift_enter_in_search_everywhere_opens_in_the_other_split(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.write("target.ts", "const target = 1;");
    work.visual.dispatch_action(crate::actions::SplitRight);
    let (origin_group, origin_tab, target_group) = work.read(|view| {
        let documents = &view.documents;
        let origin = documents.groups.focused();
        (
            origin,
            documents.active.unwrap(),
            documents.groups.other(origin).unwrap(),
        )
    });
    work.open();
    work.keys("tab tab");
    work.query("target");
    work.until(|w| {
        w.model(|m| {
            matches!(
                m.selected_row(),
                Some(Row::Result {
                    source: Tab::Files,
                    ..
                })
            )
        })
    });
    work.keys("shift-enter");
    work.until(|w| w.read(|view| view.popup.is_none() && view.documents_ready()));
    work.read(|view| {
        let docs = &view.documents;
        let opened = docs.active().unwrap();
        assert!(opened.path.ends_with("target.ts"));
        assert_eq!(docs.groups.focused(), target_group);
        assert_eq!(docs.groups.showing(opened.id), [target_group]);
        assert_eq!(docs.groups.group(origin_group).unwrap().tabs, [origin_tab]);
    });
}
