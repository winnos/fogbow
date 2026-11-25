use crate::{
    foundation::Foundation,
    state::{
        lsp::tests::{Fixture, runtime},
        theme::Appearance,
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{Entity, EntityInputHandler, TestAppContext, VisualTestContext};
use std::time::{Duration, Instant};
struct Harness {
    fixture: Fixture,
    owner: Entity<Foundation>,
    v: VisualTestContext,
}
impl Harness {
    fn new(cx: &mut TestAppContext, text: &str, capability: bool) -> Self {
        cx.executor().allow_parking();
        let fixture = Fixture::new(false);
        let script = fixture.server.clone();
        let source = std::fs::read_to_string(&script)
            .unwrap()
            .replace(
                "capabilities={}",
                if capability {
                    "capabilities={'documentHighlightProvider':True}"
                } else {
                    "capabilities={}"
                },
            )
            .replace(
                "def send(value):",
                "highlight_count = 0\n\ndef send(value):",
            )
            .replace(
                "    with open(log, 'a') as out: out.write(json.dumps(message) + '\\n')",
                r#"    if message.get('method') == 'textDocument/documentHighlight':
        highlight_count += 1
        mode = open(log + '.mode').read() if os.path.exists(log + '.mode') else 'normal'
        ack = log + '.mode-read.' + str(highlight_count)
        with open(ack + '.tmp', 'w') as out: json.dump(dict(id=message['id'], mode=mode), out)
        os.replace(ack + '.tmp', ack)
    with open(log, 'a') as out: out.write(json.dumps(message) + '\n')"#,
            )
            .replace(
                "    if method == 'shutdown':",
                r#"    if method == 'textDocument/documentHighlight':
        if mode == 'error': send(dict(id=message['id'], error=dict(code=-32603,message=mode)))
        elif mode != 'hold': send(dict(id=message['id'],result=json.load(open(log + '.answer'))))
    if method == 'shutdown':"#,
            );
        std::fs::write(fixture.log.with_extension("jsonl.answer"), r#"[{"range":{"start":{"line":0,"character":2},"end":{"line":0,"character":5}},"kind":2},{"range":{"start":{"line":0,"character":6},"end":{"line":0,"character":9}},"kind":3}]"#).unwrap();
        std::fs::write(script, source).unwrap();
        let path = fixture.root.join("a.ts");
        std::fs::write(&path, text).unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
            app.bind_keys(crate::actions::key_bindings(app));
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.lsp_environment = fixture.environment.clone();
            view.open_project(fixture.root.clone(), cx);
            view.begin_folder_trust(fixture.temp.path().join("trust"), cx);
            view.open_document(path, cx);
            view.focus_editor(window, cx);
            view
        });
        let owner = window.root(cx).unwrap();
        let mut h = Self {
            fixture,
            owner,
            v: VisualTestContext::from_window(window.into(), cx),
        };
        h.until(|view| view.trust_dialog_visible());
        h.owner
            .update(&mut h.v, |view, cx| view.answer_folder_trust(true, cx));
        h.until(|view| {
            view.language_server_ready()
                && !view
                    .documents
                    .active()
                    .unwrap()
                    .diagnostics
                    .entries
                    .is_empty()
        });
        h.v.update(|window, _| window.activate_window());
        h.v.run_until_parked();
        h
    }
    #[track_caller]
    fn until(&mut self, ready: impl Fn(&Foundation) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            self.v.run_until_parked();
            if self.owner.read_with(&self.v, |view, _| ready(view)) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "usage integration did not settle: {:?}",
                self.owner.read_with(&self.v, |view, _| view
                    .documents
                    .active()
                    .map(|doc| (doc.id, doc.path.clone())))
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn requests(&self) -> usize {
        self.fixture
            .messages()
            .iter()
            .filter(|m| m["method"] == "textDocument/documentHighlight")
            .count()
    }
    fn sent_requests(&self) -> usize {
        self.owner
            .read_with(&self.v, |v, _| usize::try_from(v.usage.requests).unwrap())
    }
    fn wait_requests(&mut self, sent: usize) {
        self.wait_for_server(|h| h.requests() >= sent);
    }
    #[track_caller]
    fn wait_for_server(&mut self, ready: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(8);
        while !ready(self) {
            self.v.run_until_parked();
            assert!(Instant::now() < deadline, "usage server log did not settle");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn wait_mode(&mut self, request: usize, mode: &str) {
        let ack = self
            .fixture
            .log
            .with_extension(format!("jsonl.mode-read.{request}"));
        self.wait_for_server(|_| ack.exists());
        let ack: serde_json::Value = serde_json::from_slice(&std::fs::read(ack).unwrap()).unwrap();
        assert_eq!(ack["mode"], mode);
        assert!(ack["id"].is_number(), "{ack}");
    }
    fn shutdown(&mut self) {
        if let Some(session) = self.owner.update(&mut self.v, |view, _| {
            view.take_language_server_for_shutdown()
        }) {
            runtime().block_on(session.shutdown());
        }
        self.v.run_until_parked();
    }
    fn marks(&self) -> Vec<(std::ops::Range<usize>, tempest_lsp::highlight::Kind)> {
        self.owner.read_with(&self.v, |v, _| {
            v.documents.active().unwrap().usages.ranges.as_ref().clone()
        })
    }
    fn settle(&mut self) {
        self.frame();
        self.owner.update(&mut self.v, |v, _| {
            if v.usage.due.is_some() {
                v.usage.due = Some(Duration::ZERO);
            }
        });
        self.frame();
        self.until(|v| v.usage_request.is_none());
        self.wait_requests(self.sent_requests());
    }
    fn open(&mut self) {
        self.caret(3);
        self.settle();
        assert_eq!(self.marks().len(), 2);
    }
    fn mode(&mut self, mode: &str) {
        std::fs::write(self.fixture.log.with_extension("jsonl.mode"), mode).unwrap();
    }
    fn frame(&mut self) {
        self.v.update(|_window, app| {
            self.owner.update(app, |view, cx| {
                view.sync_usages(cx);
                cx.notify();
            })
        });
        self.v.run_until_parked();
    }
    fn caret(&mut self, at: usize) {
        self.owner
            .update(&mut self.v, |view, cx| view.select_at(at, false, false, cx));
        self.frame();
    }
    fn compose(&mut self, text: &str) {
        self.v.update(|window, app| {
            self.owner.update(app, |view, cx| {
                view.replace_and_mark_text_in_range(None, text, None, window, cx)
            })
        });
        self.frame();
    }
    fn pending(&mut self) {
        self.owner.update(&mut self.v, |view, _| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            doc.syntax.pending_command = Some(crate::state::syntax::PendingCommand {
                id: crate::state::syntax::SyntaxCommand::MoveToMatchingBracket,
                version: doc.version,
                deadline: Duration::from_secs(1000),
            });
        });
    }
    fn text(&self) -> String {
        self.owner.read_with(&self.v, |view, _| {
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .serialize()
        })
    }
}

use tempest_lsp::highlight::Kind;
#[gpui::test]
fn resting_the_caret_requests_highlights_after_the_delay(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.caret(3);
    let before = h.requests();
    h.frame();
    assert_eq!(h.requests(), before);
    std::thread::sleep(Duration::from_millis(300));
    let delay = h.v.update(|_, app| {
        Duration::from_millis(app.global::<ThemeAdapter>().scales.motion.usage_delay_ms as u64)
    });
    h.v.executor().advance_clock(delay);
    h.frame();
    h.until(|v| !v.documents.active().unwrap().usages.ranges.is_empty());
    assert_eq!(h.requests(), before + 1);
    h.shutdown();
}
#[gpui::test]
fn the_usage_delay_waits_for_the_test_clock_not_real_time(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    let sent = |h: &Harness| h.owner.read_with(&h.v, |v, _| v.usage.requests);
    h.caret(3);
    let (before_boundary, tick) = h.owner.read_with(&h.v, |v, cx| {
        let remaining = v.usage.due.expect("the usage delay is armed") - v.executor_now(cx);
        let tick = Duration::from_millis(1);
        (remaining - tick, tick)
    });
    assert_eq!(sent(&h), 0);

    std::thread::sleep(Duration::from_millis(300));
    h.frame();
    assert_eq!(sent(&h), 0, "no request sent after the real stall");
    h.v.executor().advance_clock(before_boundary);
    h.frame();
    assert_eq!(sent(&h), 0, "still one millisecond before the usage delay");
    h.v.executor().advance_clock(tick);
    h.frame();
    assert_eq!(sent(&h), 1);
    h.until(|v| !v.documents.active().unwrap().usages.ranges.is_empty());
    assert_eq!(h.requests(), 1);
    h.shutdown();
}
#[gpui::test]
fn an_answer_for_an_older_selection_is_dropped(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.mode("hold");
    h.caret(3);
    h.settle();
    let ticket = h.owner.update(&mut h.v, |v, _| {
        v.usage.slot.begin(&v.signature_current().unwrap())
    });
    h.caret(0);
    h.owner.update(&mut h.v, |v, _| {
        assert!(!v.accept_usages(&ticket, vec![(2..5, Kind::Read)]))
    });
    assert!(h.marks().is_empty());
    h.shutdown();
}
#[gpui::test]
fn a_failed_request_leaves_the_marks_as_they_were(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.open();
    h.mode("error");
    h.v.simulate_input("z");
    let marks = h.marks();
    h.settle();
    assert!(!marks.is_empty());
    assert_eq!(h.marks(), marks);
    h.shutdown();
}
#[gpui::test]
fn moving_within_a_highlighted_range_keeps_the_marks_and_sends_nothing(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.open();
    let before = h.requests();
    let marks = h.marks();
    h.v.simulate_keystrokes("right");
    h.settle();
    assert_eq!(h.marks(), marks);
    assert_eq!(h.requests(), before);
    h.shutdown();
}
#[gpui::test]
fn moving_to_another_highlighted_usage_keeps_the_marks(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.open();
    let before = h.requests();
    let marks = h.marks();
    h.caret(7);
    h.settle();
    assert_eq!(h.marks(), marks);
    assert_eq!(h.requests(), before);
    h.shutdown();
}
#[gpui::test]
fn moving_off_the_symbol_paints_no_stale_mark(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.open();
    h.caret(0);
    assert!(h.marks().is_empty());
    h.v.update(|w, app| {
        let c = &app.global::<ThemeAdapter>().theme.color;
        assert!(
            !w.painted_quads()
                .iter()
                .any(|q| q.background == color(c.editor_usage_read).into()
                    || q.background == color(c.editor_usage_write).into())
        );
    });
    h.shutdown();
}
#[gpui::test]
fn typing_shifts_the_marks_with_their_text_before_the_new_answer(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.open();
    h.mode("hold");
    // At the edge of the first mark, that mark drops and the other shifts.
    h.caret(2);
    h.v.simulate_input("z");
    h.frame();
    assert_eq!(h.marks(), vec![(7..10, Kind::Write)]);
    h.v.update(|w, app| {
        let c = &app.global::<ThemeAdapter>().theme.color;
        assert!(
            w.painted_quads()
                .iter()
                .any(|q| q.background == color(c.editor_usage_write).into())
        );
    });
    h.shutdown();
}
#[gpui::test]
fn typing_at_the_end_of_a_highlighted_word_keeps_the_other_marks(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.open();
    h.mode("hold");
    h.caret(5);
    h.v.simulate_input("z");
    h.frame();
    assert_eq!(h.marks(), vec![(7..10, Kind::Write)]);
    assert!(h.owner.read_with(&h.v, |v, _| v.usage.due.is_some()));
    h.shutdown();
}
#[gpui::test]
fn typing_before_a_highlighted_word_shifts_it_and_requests_again(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.open();
    h.mode("hold");
    h.caret(2);
    h.v.simulate_input("z");
    h.frame();
    assert_eq!(h.marks(), vec![(7..10, Kind::Write)]);
    assert!(h.owner.read_with(&h.v, |v, _| v.usage.due.is_some()));
    h.shutdown();
}
#[gpui::test]
fn an_edit_inside_a_marked_range_drops_that_range_only(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.open();
    h.mode("hold");
    h.v.simulate_input("z");
    h.frame();
    assert_eq!(h.marks(), vec![(7..10, Kind::Write)]);
    h.shutdown();
}
#[gpui::test]
fn undo_shifts_the_marks_back(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.open();
    h.mode("hold");
    h.v.simulate_input("z");
    h.frame();
    assert_eq!(h.marks(), vec![(7..10, Kind::Write)]);
    h.v.simulate_keystrokes("cmd-z");
    h.frame();
    assert_eq!(h.marks(), vec![(6..9, Kind::Write)]);
    h.shutdown();
}
#[gpui::test]
fn cancelling_composition_retries_an_answer_rejected_while_marked(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.mode("hold");
    h.caret(3);
    h.owner
        .update(&mut h.v, |v, _| v.usage.due = Some(Duration::ZERO));
    h.frame();
    let ticket = h.owner.update(&mut h.v, |v, _| {
        assert!(v.usage_request.is_some());
        v.usage.slot.begin(&v.signature_current().unwrap())
    });
    h.compose("ế");
    h.owner.update(&mut h.v, |v, _| {
        assert!(!v.accept_usages(&ticket, vec![(2..5, Kind::Read)]));
        v.usage_request = None;
    });
    let sent_before = h.sent_requests();
    h.wait_mode(sent_before, "hold");
    h.mode("normal");
    h.wait_requests(sent_before);
    let before = h.requests();
    h.owner.update(&mut h.v, |v, _| v.clear_composition());
    h.settle();
    assert_eq!(h.text(), "x foo foo");
    assert_eq!(h.sent_requests(), sent_before + 1);
    assert_eq!(
        h.requests(),
        before + 1,
        "cancelled composition did not re-arm usages"
    );
    assert_eq!(h.marks().len(), 2);
    h.shutdown();
}
#[gpui::test]
fn no_request_during_a_composition(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.caret(0);
    h.v.simulate_input("z");
    assert!(h.text().starts_with('z'));
    h.compose("ế");
    let n = h.requests();
    h.settle();
    assert_eq!(h.requests(), n);
    h.shutdown();
}
#[gpui::test]
fn no_request_with_several_carets_and_existing_marks_are_cleared(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.open();
    let n = h.requests();
    h.owner.update(&mut h.v, |v, _| {
        v.documents
            .get_mut(v.documents.active.unwrap())
            .unwrap()
            .selections
            .selections
            .push(tempest_text::Selection::caret(7));
    });
    h.settle();
    assert!(h.marks().is_empty());
    assert_eq!(h.requests(), n);
    h.shutdown();
}
#[gpui::test]
fn no_request_while_a_syntax_command_is_pending_and_one_goes_out_after_it_ran(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.caret(3);
    h.pending();
    let n = h.requests();
    h.settle();
    assert_eq!(h.requests(), n);
    h.owner.update(&mut h.v, |v, _| {
        v.documents
            .get_mut(v.documents.active.unwrap())
            .unwrap()
            .syntax
            .pending_command = None
    });
    h.settle();
    assert_eq!(h.requests(), n + 1);
    h.shutdown();
}
#[gpui::test]
fn highlights_work_in_a_read_only_document(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.owner.update(&mut h.v, |v, _| {
        v.documents
            .get_mut(v.documents.active.unwrap())
            .unwrap()
            .read_only_reason = Some("read only".into())
    });
    h.open();
    h.shutdown();
}
#[gpui::test]
fn setting_off_clears_the_marks_and_sends_nothing(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.open();
    let n = h.requests();
    h.owner
        .update(&mut h.v, |v, _| v.settings.usage_highlight = false);
    h.settle();
    assert!(h.marks().is_empty());
    assert_eq!(h.requests(), n);
    h.shutdown();
}
#[gpui::test]
fn a_cmd_d_session_clears_the_marks(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.open();
    h.v.simulate_keystrokes("cmd-d");
    h.frame();
    assert!(h.marks().is_empty());
    h.shutdown();
}
#[test]
fn a_mark_edge_never_splits_a_grapheme() {
    let b = tempest_text::Buffer::new("e\u{301}👩‍💻");
    let mut ranges = vec![(1..2, Kind::Read), (5..8, Kind::Write)];
    crate::state::usages::round_ranges(&b, &mut ranges);
    assert_eq!(ranges, vec![(0..3, Kind::Read), (3..14, Kind::Write)]);
}

#[gpui::test]
fn leaving_the_document_clears_its_marks(cx: &mut TestAppContext) {
    for cause in ["tab", "switcher", "quick-open", "close", "jump"] {
        let mut h = Harness::new(cx, "x foo foo", true);
        let first = h.owner.read_with(&h.v, |v, _| v.documents.active.unwrap());
        let other = h.fixture.root.join("b.ts");
        std::fs::write(&other, "other").unwrap();
        h.owner
            .update(&mut h.v, |v, cx| v.open_document(other.clone(), cx));
        let expected = std::fs::canonicalize(&other).unwrap();
        h.until(|v| {
            v.documents
                .active()
                .is_some_and(|d| d.path == expected && d.buffer.is_some())
        });
        let second = h.owner.read_with(&h.v, |v, _| v.documents.active.unwrap());
        h.v.update(|w, app| h.owner.update(app, |v, cx| v.switch_document(first, w, cx)));
        h.frame();
        h.open();
        match cause {
            "tab" => {
                let selector: &'static str =
                    Box::leak(format!("document-tab-{second}").into_boxed_str());
                let tab = h.v.debug_bounds(selector).unwrap();
                h.v.simulate_click(tab.center(), Default::default());
            }
            "switcher" => h.v.simulate_keystrokes("ctrl-tab enter"),
            "quick-open" => h
                .owner
                .update(&mut h.v, |v, cx| v.open_document(other.clone(), cx)),
            "close" => h.owner.update(&mut h.v, |v, cx| v.close_tab_action(cx)),
            "jump" => {
                let key = tempest_project::DocumentKey::new(&other).unwrap();
                h.owner.update(&mut h.v, |v, cx| {
                    let id = v.documents.activate_navigation(&key, None).unwrap();
                    v.place_navigation(id, 0, cx);
                });
            }
            _ => unreachable!(),
        }
        h.frame();
        assert!(
            h.owner.read_with(&h.v, |v, _| v
                .documents
                .get(first)
                .is_none_or(|doc| doc.usages.ranges.is_empty())),
            "{cause}"
        );
        h.shutdown();
    }
}
#[gpui::test]
fn no_request_in_a_large_file(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.owner.update(&mut h.v, |v, _| {
        v.documents
            .get_mut(v.documents.active.unwrap())
            .unwrap()
            .mode = crate::state::file_policy::FileMode::Large {
            size_bytes: 20_000_001,
        }
    });
    let n = h.requests();
    h.settle();
    assert_eq!(h.requests(), n);
    assert!(h.marks().is_empty());
    h.shutdown();
}
#[gpui::test]
fn server_stop_clears_the_marks(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.open();
    h.owner.update(&mut h.v, |v, cx| {
        v.receive_language_event(
            v.lsp_epoch,
            crate::state::lsp::Event::State {
                server: tempest_lsp::lifecycle::ServerId(1),
                state: tempest_lsp::lifecycle::State::Stopped("test".into()),
                connection: None,
            },
            cx,
        )
    });
    assert!(h.marks().is_empty());
    h.shutdown();
}
#[gpui::test]
fn restart_clears_the_marks(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.open();
    h.owner
        .update(&mut h.v, |v, cx| assert!(v.restart_language_server(cx)));
    assert!(h.marks().is_empty());
    h.until(|v| !v.lsp_restart_running);
    h.shutdown();
}
#[gpui::test]
fn the_list_stops_at_the_limit(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    let result = vec![
        serde_json::json!({"range":{"start":{"line":0,"character":2},"end":{"line":0,"character":5}},"kind":2});
        20_001
    ];
    std::fs::write(
        h.fixture.log.with_extension("jsonl.answer"),
        serde_json::to_vec(&result).unwrap(),
    )
    .unwrap();
    h.caret(3);
    h.settle();
    assert_eq!(h.marks().len(), crate::state::usages::Usages::LIMIT);
    h.shutdown();
}
#[gpui::test]
fn every_edit_schedules_a_new_request_even_with_the_caret_on_a_mark(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.open();
    h.mode("hold");
    let n = h.requests();
    h.v.simulate_keystrokes("alt-cmd-f");
    h.v.simulate_input("x");
    h.v.simulate_keystrokes("tab");
    h.v.simulate_input("xx");
    h.v.dispatch_action(crate::actions::ReplaceAll);
    h.v.update(|w, app| h.owner.update(app, |v, cx| v.focus_editor(w, cx)));
    h.frame();
    assert_eq!(h.text(), "xx foo foo");
    h.owner.read_with(&h.v, |v, _| {
        let d = v.documents.active().unwrap();
        assert!(d.usages.contains(d.selections.selections[0].head));
        assert_ne!(d.usages.answered, d.version);
        assert!(v.usage.due.is_some());
    });
    h.settle();
    assert_eq!(h.requests(), n + 1);
    h.shutdown();
}
#[gpui::test]
fn async_marks_never_touch_selections_history_or_pairs(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.caret(9);
    h.v.simulate_input("(");
    let before = h.owner.read_with(&h.v, |v, _| {
        let d = v.documents.active().unwrap();
        (d.selections.clone(), d.history.version(), d.version)
    });
    h.settle();
    assert!(!h.marks().is_empty());
    assert_eq!(
        before,
        h.owner.read_with(&h.v, |v, _| {
            let d = v.documents.active().unwrap();
            (d.selections.clone(), d.history.version(), d.version)
        })
    );
    h.v.simulate_input(")");
    assert_eq!(h.text(), "x foo foo()");
    h.shutdown();
}
#[gpui::test]
fn read_and_write_ranges_use_their_tokens(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.open();
    for appearance in [Appearance::Dark, Appearance::Light] {
        h.v.update(|_, app| app.set_global(ThemeAdapter::new(appearance)));
        h.frame();
        h.v.update(|w, app| {
            let a = app.global::<ThemeAdapter>();
            let q = w.painted_quads();
            for ink in [
                a.theme.color.editor_usage_read,
                a.theme.color.editor_usage_write,
            ] {
                let quad = q
                    .iter()
                    .find(|q| q.background == color(ink).into())
                    .unwrap();
                assert_eq!(
                    quad.border_widths.top,
                    length(a.scales.space.step_0).scale(w.scale_factor())
                );
                assert_eq!(
                    quad.corner_radii.top_left,
                    length(a.scales.radius.xs).scale(w.scale_factor())
                );
            }
        });
    }
    h.shutdown();
}
#[gpui::test]
fn only_visible_rows_are_visited_for_paint(cx: &mut TestAppContext) {
    let text = "foo\n".repeat(20_000);
    let mut h = Harness::new(cx, &text, true);
    h.owner.update(&mut h.v, |v, _| {
        let d = v.documents.get_mut(v.documents.active.unwrap()).unwrap();
        d.usages.replace(
            (0..20_000)
                .map(|i| (i * 4..i * 4 + 3, Kind::Read))
                .collect(),
        );
        d.usages.version = d.version;
        d.usages.answered = d.version;
    });
    crate::editor::USAGE_ROW_LOOKUPS.with(|n| n.set(0));
    h.frame();
    let lookups = crate::editor::USAGE_ROW_LOOKUPS.with(std::cell::Cell::get);
    assert!(lookups > 0 && lookups < 500, "{lookups} row lookups");
    h.shutdown();
}
#[gpui::test]
fn marks_after_the_caret_follow_the_editor_marked_text(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.open();
    h.v.simulate_input("z");
    assert_eq!(h.text(), "x fzoo foo");
    // Undo restores the untouched second mark; composition is a paint-only preview.
    h.v.simulate_keystrokes("cmd-z");
    h.caret(3);
    let before = h.marks();
    h.compose("ế");
    assert_eq!(h.marks(), before);
    h.v.update(|w, app| {
        h.owner.read_with(app, |v, cx| {
            let b = v.input.bounds.unwrap().1;
            let rect = v
                .input_range_bounds(7..10, b, w, cx)
                .unwrap()
                .scale(w.scale_factor());
            let ink = color(cx.global::<ThemeAdapter>().theme.color.editor_usage_write);
            assert!(
                w.painted_quads()
                    .iter()
                    .any(|q| q.background == ink.into() && q.bounds.origin.x == rect.origin.x)
            );
        })
    });
    h.shutdown();
}
fn paint_order(cx: &mut TestAppContext, which: &str) {
    let mut h = Harness::new(cx, "x foo foo", true);
    h.open();
    h.v.simulate_keystrokes("cmd-f");
    h.v.simulate_input("foo");
    h.v.run_until_parked();
    h.v.update(|w, app| h.owner.update(app, |v, cx| v.focus_editor(w, cx)));
    h.frame();
    h.v.update(|w, app| {
        let c = &app.global::<ThemeAdapter>().theme.color;
        let quads = w.painted_quads();
        let usage = quads
            .iter()
            .find(|q| q.background == color(c.editor_usage_read).into())
            .unwrap();
        let top = quads
            .iter()
            .find(|q| match which {
                "match" => q.background == color(c.editor_find_match_current).into(),
                "selection" => q.background == color(c.editor_selection).into(),
                _ => q.border_color == color(c.editor_find_match_current_border),
            })
            .unwrap();
        assert!(usage.order < top.order);
    });
    h.shutdown();
}
#[gpui::test]
fn find_match_fill_is_painted_above_a_usage_fill(cx: &mut TestAppContext) {
    paint_order(cx, "match");
}
#[gpui::test]
fn selection_is_painted_above_a_usage_fill(cx: &mut TestAppContext) {
    paint_order(cx, "selection");
}
#[gpui::test]
fn current_match_outline_is_painted_above_a_selected_usage(cx: &mut TestAppContext) {
    paint_order(cx, "outline");
}
