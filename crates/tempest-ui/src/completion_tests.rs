//! Completion tests use a framed session and the registered platform input path.
use crate::{
    foundation::Foundation,
    state::{
        completion::{self, List},
        lsp::tests::{Fixture, runtime},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{Entity, EntityInputHandler, TestAppContext, VisualTestContext};
use std::time::Duration;

struct Harness {
    fixture: Fixture,
    owner: Entity<Foundation>,
    v: VisualTestContext,
}
impl Harness {
    fn new(cx: &mut TestAppContext, text: &str, capability: bool) -> Self {
        Self::with_resolve(cx, text, capability, true)
    }
    fn with_resolve(cx: &mut TestAppContext, text: &str, capability: bool, resolve: bool) -> Self {
        cx.executor().allow_parking();
        let fixture = Fixture::new(false);
        let source = std::fs::read_to_string(&fixture.server).unwrap()
            .replace("import json, os, sys", "import json, os, sys, threading, time\nlock = threading.Lock()")
            .replace("def send(value):", "def unlocked_send(value):")
            .replacen("while True:", "def send(value):\n    with lock: unlocked_send(value)\n\ndef respond(message, result, mode):\n    if mode == 'hold':\n        open(log + '.held-' + str(message['id']), 'w').close()\n        while not os.path.exists(log + ('.resolve-release' if message['method'] == 'completionItem/resolve' else '.release')): time.sleep(0.002)\n    if mode == 'error': send(dict(id=message['id'],error=dict(code=-32603,message='failure')))\n    elif mode != 'timeout': send(dict(id=message['id'],result=result))\n\nwhile True:", 1)
            .replace("capabilities={}", if capability { "capabilities={'completionProvider':dict(triggerCharacters=['.'], resolveProvider=True)}" } else { "capabilities={}" })
            .replace("    if method == 'shutdown':", r#"    if method in ('textDocument/completion', 'completionItem/resolve'):
        resolving = method == 'completionItem/resolve'
        suffix = '.resolve' if resolving else '.answer'
        modefile = log + ('.resolve-mode' if resolving else '.mode')
        mode = open(modefile).read() if os.path.exists(modefile) else 'normal'
        if resolving:
            result = dict(message['params'], detail='resolved detail', documentation='resolved documentation')
            if os.path.exists(log + suffix): result.update(json.load(open(log + suffix)))
        else:
            result = json.load(open(log + suffix))
        threading.Thread(target=respond, args=(message, result, mode), daemon=True).start()
    if method == 'shutdown':"#);
        let source = source
            .replace("    elif mode != 'timeout': send(dict(id=message['id'],result=result))", "    elif mode != 'timeout':\n        send(dict(id=message['id'],result=result))\n        if message['method'] == 'completionItem/resolve': open(log + '.resolve-replied', 'w').close()")
            .replace("    if method == 'shutdown':", "    if method == 'test/resolveBarrier':\n        while not os.path.exists(log + '.resolve-replied'): time.sleep(0.002)\n        send(dict(id=message['id'], result=None))\n    if method == 'shutdown':");
        let source = source.replace(
            "resolveProvider=True",
            if resolve {
                "resolveProvider=True"
            } else {
                "resolveProvider=False"
            },
        );
        std::fs::write(&fixture.server, source).unwrap();
        std::fs::write(
            fixture.log.with_extension("jsonl.answer"),
            serde_json::json!({"isIncomplete": false, "items": [
                {"label":"alpha"}, {"label":"alpine"}, {"label":"beta"}, {"label":"$value"},
                {"label":"tiếng"}, {"label":"ê"}, {"label":"ế"}
            ]})
            .to_string(),
        )
        .unwrap();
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
            view.settings.postfix_enabled = false;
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
        h.until(|v| v.trust_dialog_visible());
        h.owner
            .update(&mut h.v, |v, cx| v.answer_folder_trust(true, cx));
        h.until(|v| {
            v.language_server_ready()
                && v.documents
                    .active()
                    .is_some_and(|d| !d.diagnostics.entries.is_empty())
        });
        h.v.update(|w, _| w.activate_window());
        h.v.run_until_parked();
        h
    }
    #[track_caller]
    fn until(&mut self, ready: impl Fn(&Foundation) -> bool) {
        // This polls external process readiness, never a latency acceptance bound.
        for _ in 0..8000 {
            self.v.update(|w, app| {
                w.simulate_next_frame(app);
            });
            self.v.run_until_parked();
            if self.owner.read_with(&self.v, |v, _| ready(v)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!(
            "completion session did not settle: {:?}",
            self.owner
                .read_with(&self.v, |v, _| v.documents.active().map(|d| (
                    d.buffer.as_ref().map(|b| b.serialize()),
                    d.version,
                    d.selections.clone(),
                    d.completion.armed.clone(),
                    d.completion.requesting.clone(),
                    d.completion.showing.as_ref().map(|l| (
                        l.id,
                        l.query.clone(),
                        l.view.clone(),
                        l.resolve.clone()
                    ))
                )))
        );
    }
    fn frame(&mut self) {
        self.v.update(|w, app| {
            self.owner.update(app, |v, cx| {
                v.sync_completion(w, cx);
                cx.notify();
            })
        });
        self.v.run_until_parked();
    }
    fn advance(&mut self, ms: u64) {
        self.v.executor().advance_clock(Duration::from_millis(ms));
        self.frame();
    }
    fn caret(&mut self, byte: usize) {
        self.owner
            .update(&mut self.v, |v, cx| v.select_at(byte, false, false, cx));
        self.frame();
    }
    fn text(&self) -> String {
        self.owner.read_with(&self.v, |v, _| {
            v.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .serialize()
        })
    }
    fn count(&self, method: &str) -> usize {
        self.fixture
            .messages()
            .iter()
            .filter(|m| m["method"] == method)
            .count()
    }
    fn requests(&self) -> usize {
        self.count("textDocument/completion")
    }
    fn list(&self) -> Option<List> {
        self.owner.read_with(&self.v, |v, _| {
            v.documents.active().unwrap().completion.showing.clone()
        })
    }
    fn shown(&self) -> bool {
        self.list().is_some()
    }
    fn ready(&mut self) {
        self.until(|v| {
            v.documents
                .active()
                .unwrap()
                .completion
                .showing
                .as_ref()
                .is_some_and(|l| !l.view.is_empty())
        });
    }
    fn open(&mut self) {
        self.owner
            .update(&mut self.v, |v, cx| assert!(v.trigger_completion(cx)));
        self.ready();
    }
    fn mode(&self, mode: &str) {
        std::fs::write(self.fixture.log.with_extension("jsonl.mode"), mode).unwrap();
    }
    fn answer(&self, incomplete: bool, labels: &[&str]) {
        let items: Vec<_> = labels
            .iter()
            .map(|label| serde_json::json!({"label":label}))
            .collect();
        std::fs::write(
            self.fixture.log.with_extension("jsonl.answer"),
            serde_json::json!({"isIncomplete":incomplete,"items":items}).to_string(),
        )
        .unwrap();
    }
    fn compose(&mut self, text: &str) {
        self.v.update(|w, app| {
            self.owner.update(app, |v, cx| {
                v.replace_and_mark_text_in_range(None, text, None, w, cx)
            })
        });
        self.frame();
    }
    fn pending(&mut self) {
        self.owner.update(&mut self.v, |v, _| {
            v.documents
                .get_mut(v.documents.active.unwrap())
                .unwrap()
                .syntax
                .pending_command = Some(crate::state::syntax::PendingCommand {
                id: crate::state::syntax::SyntaxCommand::MoveToMatchingBracket,
                version: v.documents.active().unwrap().version,
                deadline: Duration::from_secs(1000),
            });
        });
    }
    fn shutdown(&mut self) {
        if let Some(session) = self
            .owner
            .update(&mut self.v, |v, _| v.take_language_server_for_shutdown())
        {
            runtime().block_on(session.shutdown());
        }
        self.v.run_until_parked();
    }
    fn no_request(&self) {
        assert_eq!(self.requests(), 0);
        self.owner.read_with(&self.v, |v, _| {
            assert!(
                v.documents
                    .active()
                    .unwrap()
                    .completion
                    .requesting
                    .is_none()
            )
        });
    }
    fn resolve_mode(&self, mode: &str) {
        std::fs::write(self.fixture.log.with_extension("jsonl.resolve-mode"), mode).unwrap();
    }
    fn resolve_answer(&self, value: serde_json::Value) {
        std::fs::write(
            self.fixture.log.with_extension("jsonl.resolve"),
            value.to_string(),
        )
        .unwrap();
    }
    fn resolves(&self) -> usize {
        self.count("completionItem/resolve")
    }
    fn resolve_state(&self, index: u32) -> Option<completion::ResolveState> {
        self.list().and_then(|l| l.resolve.get(&index).cloned())
    }
    fn wait_messages(&mut self, method: &str, count: usize) {
        for _ in 0..8000 {
            self.v.update(|w, app| {
                w.simulate_next_frame(app);
            });
            self.v.run_until_parked();
            if self.count(method) >= count {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("missing {method} request {count}");
    }
    fn resolved(&mut self, index: u32) -> completion::ResolvedAnswer {
        self.until(|v| {
            v.documents
                .active()
                .unwrap()
                .completion
                .showing
                .as_ref()
                .and_then(|l| l.resolve.get(&index))
                .is_some_and(|s| matches!(s, completion::ResolveState::Resolved(_)))
        });
        let Some(completion::ResolveState::Resolved(answer)) = self.resolve_state(index) else {
            unreachable!()
        };
        answer
    }
    fn select_row(&mut self, row: usize) {
        self.owner.update(&mut self.v, |v, _| {
            v.documents
                .get_mut(v.documents.active.unwrap())
                .unwrap()
                .completion
                .showing
                .as_mut()
                .unwrap()
                .selected = row
        });
        self.frame();
    }
    fn release(&self) {
        std::fs::write(self.fixture.log.with_extension("jsonl.resolve-release"), "").unwrap();
    }
}

#[gpui::test]
fn the_selected_row_is_resolved_eagerly_once(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "a", true);
    h.caret(1);
    h.open();
    let answer = h.resolved(0);
    assert_eq!(answer.detail.as_deref(), Some("resolved detail"));
    for _ in 0..4 {
        h.frame();
        h.advance(1000);
    }
    assert_eq!(h.resolves(), 1);
    assert_eq!(h.text(), "a");
    h.shutdown();
}
#[gpui::test]
fn changing_rows_drops_the_older_reply(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "a", true);
    h.resolve_mode("hold");
    h.caret(1);
    h.open();
    h.wait_messages("completionItem/resolve", 1);
    h.select_row(1);
    h.wait_messages("completionItem/resolve", 2);
    h.release();
    let index = h.list().unwrap().view[1].item;
    let answer = h.resolved(index);
    assert_eq!(answer.identity.index, index);
    assert!(matches!(
        h.resolve_state(0),
        Some(completion::ResolveState::Failed(
            completion::ResolveFailure::Closed
        ))
    ));
    assert_eq!(h.resolves(), 2);
    assert_eq!(h.text(), "a");
    h.shutdown();
}
#[gpui::test]
fn no_resolve_without_a_resolve_provider(cx: &mut TestAppContext) {
    let mut h = Harness::with_resolve(cx, "a", true, false);
    h.caret(1);
    h.open();
    for _ in 0..3 {
        h.frame();
        h.advance(1000);
    }
    assert_eq!(h.resolves(), 0);
    assert!(matches!(
        h.resolve_state(0),
        Some(completion::ResolveState::Failed(
            completion::ResolveFailure::Unsupported
        ))
    ));
    h.shutdown();
}
#[gpui::test]
fn a_failed_or_timed_out_resolve_is_not_retried(cx: &mut TestAppContext) {
    for (mode, expected) in [
        ("error", completion::ResolveFailure::Error),
        ("timeout", completion::ResolveFailure::Timeout),
    ] {
        let mut h = Harness::new(cx, "a", true);
        h.resolve_mode(mode);
        h.caret(1);
        h.open();
        h.until(|v| v.documents.active().unwrap().completion.showing.as_ref().and_then(|l| l.resolve.get(&0))
            .is_some_and(|s| matches!(s, completion::ResolveState::Failed(reason) if reason == &expected)));
        for _ in 0..4 {
            h.advance(1000);
            h.frame();
        }
        assert_eq!(h.resolves(), 1);
        assert_eq!(h.text(), "a");
        h.shutdown();
    }
}
fn displaced_resolve(cx: &mut TestAppContext, edit: &str) {
    let mut h = Harness::new(cx, "// header\n a", true);
    h.caret(12);
    h.open();
    h.resolved(0);
    let count = h.resolves();
    h.mode("hold");
    h.owner.update(&mut h.v, |v, _| {
        v.documents
            .get_mut(v.documents.active.unwrap())
            .unwrap()
            .completion
            .showing
            .as_mut()
            .unwrap()
            .selected = 1
    });
    edit_before_word(&mut h, edit);
    h.advance(1000);
    assert!(h.list().unwrap().displaced);
    let index = h.list().unwrap().view[1].item;
    assert!(matches!(
        h.resolve_state(index),
        Some(completion::ResolveState::Failed(
            completion::ResolveFailure::Displaced
        ))
    ));
    assert_eq!(h.resolves(), count);
    h.shutdown();
}
#[gpui::test]
fn no_resolve_for_a_displaced_list(cx: &mut TestAppContext) {
    displaced_resolve(cx, " ");
}
#[gpui::test]
fn a_resolve_after_an_edit_before_the_word_is_never_sent(cx: &mut TestAppContext) {
    displaced_resolve(cx, "// above\n");
}
#[gpui::test]
fn no_resolve_while_marked_and_a_reply_during_a_composition_is_stored_without_changing_the_view(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, "", true);
    h.v.simulate_input("a");
    assert_eq!(h.text(), "a");
    h.compose("ế");
    h.owner
        .update(&mut h.v, |v, cx| assert!(!v.trigger_completion(cx)));
    h.advance(1000);
    assert_eq!(h.resolves(), 0);
    h.v.update(|w, app| h.owner.update(app, |v, cx| v.unmark_text(w, cx)));
    h.v.simulate_keystrokes("cmd-a");
    h.v.simulate_input("a");
    h.resolve_mode("hold");
    h.open();
    h.wait_messages("completionItem/resolve", 1);
    let before = h.list().unwrap();
    assert!(
        h.owner
            .read_with(&h.v, |v, _| v.completion_ui.resolved_view.is_none())
    );
    h.compose("l");
    h.release();
    h.resolved(0);
    assert!(
        h.owner
            .read_with(&h.v, |v, _| v.completion_ui.resolved_view.is_none())
    );
    let after = h.list().unwrap();
    assert_eq!(after.view, before.view);
    assert_eq!(after.selected, before.selected);
    assert_eq!(h.resolves(), 1);
    h.v.update(|w, app| h.owner.update(app, |v, cx| v.unmark_text(w, cx)));
    h.frame();
    assert!(
        h.owner
            .read_with(&h.v, |v, _| v.completion_ui.resolved_view.is_some())
    );
    h.shutdown();
}
fn additional_at(line: usize, text: &str) -> serde_json::Value {
    serde_json::json!({"additionalTextEdits":[{"range":{"start":{"line":line,"character":0},"end":{"line":line,"character":0}},"newText":text}]})
}
fn apply_resolved_plan(h: &mut Harness, answer: &completion::ResolvedAnswer) {
    h.owner.update(&mut h.v, |v, _| {
        let doc = v.documents.get_mut(v.documents.active.unwrap()).unwrap();
        let list = doc.completion.showing.as_ref().unwrap();
        let item =
            crate::state::completion_accept::AcceptItem::from_list(list, answer.identity.index)
                .unwrap();
        let plan = crate::state::completion_accept::plan(doc, &item, Some(answer), false).unwrap();
        assert!(plan.warnings.is_empty(), "{:?}", plan.warnings);
        doc.apply(
            &plan.transaction,
            tempest_text::EditKind::Isolated,
            Duration::ZERO,
        )
        .unwrap();
    });
}
#[gpui::test]
fn a_resolve_after_typing_past_the_request_caret_maps_its_imports(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "a\nfooter\n", true);
    h.caret(1);
    h.resolve_mode("hold");
    h.resolve_answer(additional_at(1, "imported\n"));
    h.open();
    h.wait_messages("completionItem/resolve", 1);
    let sent_version = h
        .owner
        .read_with(&h.v, |v, _| v.documents.active().unwrap().version);
    h.v.simulate_input("lp");
    assert_eq!(h.text(), "alp\nfooter\n");
    h.release();
    let answer = h.resolved(0);
    assert_eq!(answer.version, sent_version);
    apply_resolved_plan(&mut h, &answer);
    assert_eq!(h.text(), "alpha\nimported\nfooter\n");
    h.shutdown();
}
#[gpui::test]
fn a_resolve_after_a_multi_line_edit_above_maps_or_fails_safely(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "// h\n a\nfooter\n", true);
    h.caret(7);
    h.resolve_mode("hold");
    h.resolve_answer(additional_at(0, "imported\n"));
    h.open();
    h.wait_messages("completionItem/resolve", 1);
    h.mode("hold");
    edit_before_word(&mut h, "// new\n");
    h.release();
    // Keep the replacement list held: the earlier resolve may map, but never edits by itself.
    let answer = h.resolved(0);
    assert_eq!(h.text(), "// new\n// h\n a\nfooter\n");
    apply_resolved_plan(&mut h, &answer);
    assert_eq!(h.text(), "// new\nimported\n// h\n alpha\nfooter\n");
    h.shutdown();
}
#[gpui::test]
fn a_resolve_held_across_a_list_replacement_is_dropped(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "a", true);
    h.caret(1);
    h.resolve_mode("hold");
    h.open();
    h.wait_messages("completionItem/resolve", 1);
    let old = h.list().unwrap().id;
    h.resolve_answer(serde_json::json!({"detail":"new list detail"}));
    h.open();
    h.wait_messages("completionItem/resolve", 2);
    let new = h.list().unwrap().id;
    assert_ne!(old, new);
    h.release();
    let answer = h.resolved(0);
    assert_eq!(answer.identity.list, new);
    assert_eq!(answer.detail.as_deref(), Some("new list detail"));
    h.shutdown();
}
#[gpui::test]
fn a_resolve_across_an_nfd_edit_keeps_grapheme_edges(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "e\nfooter\n", true);
    h.caret(1);
    h.resolve_mode("hold");
    h.resolve_answer(additional_at(1, "imported\n"));
    h.open();
    h.wait_messages("completionItem/resolve", 1);
    h.v.simulate_input("\u{302}\u{301}");
    assert_eq!(h.text(), "e\u{302}\u{301}\nfooter\n");
    h.release();
    let index = h.list().unwrap().view[h.list().unwrap().selected].item;
    let answer = h.resolved(index);
    h.owner.read_with(&h.v, |v, _| {
        let doc = v.documents.active().unwrap();
        if let completion::Additional::Valid(edits) = &answer.additional {
            for (range, _) in edits {
                let mapped = doc
                    .completion
                    .log
                    .map(range.clone(), answer.version)
                    .unwrap();
                assert!(completion::grapheme_boundary(
                    doc.buffer.as_ref().unwrap(),
                    mapped.start
                ));
                assert!(completion::grapheme_boundary(
                    doc.buffer.as_ref().unwrap(),
                    mapped.end
                ));
            }
        } else {
            panic!("valid import expected")
        }
    });
    apply_resolved_plan(&mut h, &answer);
    let text = h.text();
    assert!(text.contains("\nimported\nfooter\n"));
    assert!(!text.contains('\u{302}'));
    h.shutdown();
}

#[gpui::test]
fn typing_an_identifier_requests_after_the_delay(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "", true);
    h.v.simulate_input("a");
    assert_eq!(h.text(), "a");
    h.advance(49);
    h.no_request();
    h.advance(1);
    h.ready();
    assert_eq!(h.requests(), 1);
    h.shutdown();
}
#[gpui::test]
fn a_trigger_character_requests_at_once(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "obj", true);
    h.caret(3);
    h.v.simulate_input(".");
    h.ready();
    assert_eq!(h.requests(), 1);
    let request = h
        .fixture
        .messages()
        .into_iter()
        .find(|m| m["method"] == "textDocument/completion")
        .unwrap();
    assert_eq!(request["params"]["context"]["triggerCharacter"], ".");
    assert_eq!(h.list().unwrap().word_start, 4);
    h.shutdown();
}
#[gpui::test]
fn auto_off_stops_identifier_and_trigger_requests_but_not_the_action(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "", true);
    h.owner
        .update(&mut h.v, |v, _| v.settings.completion_auto = false);
    h.v.simulate_input("a.");
    h.advance(1000);
    h.no_request();
    h.open();
    assert!(h.list().unwrap().manual);
    assert_eq!(h.requests(), 1);
    h.shutdown();
}
#[gpui::test]
fn an_idle_deadline_with_no_edit_requests_once(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "", true);
    h.v.simulate_input("a");
    let version = h
        .owner
        .read_with(&h.v, |v, _| v.documents.active().unwrap().version);
    h.advance(50);
    h.ready();
    h.advance(1000);
    h.frame();
    assert_eq!(h.requests(), 1);
    assert_eq!(
        h.owner
            .read_with(&h.v, |v, _| v.documents.active().unwrap().version),
        version
    );
    h.shutdown();
}
#[gpui::test]
fn focus_loss_and_a_delay_change_cancel_the_armed_request(cx: &mut TestAppContext) {
    for focus in [true, false] {
        let mut h = Harness::new(cx, "", true);
        h.v.simulate_input("a");
        h.v.update(|w, app| {
            h.owner.update(app, |v, cx| {
                if focus {
                    v.open_find(w, cx);
                } else {
                    v.settings.completion_delay = 100;
                }
            })
        });
        h.advance(1000);
        h.no_request();
        h.shutdown();
    }
}
#[gpui::test]
fn delay_setting_is_read_live(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "", true);
    h.owner
        .update(&mut h.v, |v, _| v.settings.completion_delay = 125);
    h.v.simulate_input("a");
    h.advance(124);
    h.no_request();
    h.advance(1);
    h.ready();
    h.shutdown();
}
#[gpui::test]
fn a_character_typed_in_the_find_field_requests_nothing(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "text", true);
    h.v.simulate_keystrokes("cmd-f");
    let notes = completion::NOTE_CALLS.with(|n| n.get());
    h.v.simulate_input("a");
    h.advance(1000);
    h.no_request();
    assert_eq!(h.text(), "text");
    assert_eq!(completion::NOTE_CALLS.with(|n| n.get()), notes);
    h.shutdown();
}
#[gpui::test]
fn a_paste_requests_nothing(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "", true);
    h.v.update(|_, app| app.write_to_clipboard(gpui::ClipboardItem::new_string("alpha".into())));
    h.v.simulate_keystrokes("cmd-v");
    assert_eq!(h.text(), "alpha");
    h.advance(1000);
    h.no_request();
    h.shutdown();
}
#[gpui::test]
fn no_request_while_a_syntax_command_is_pending_and_one_goes_out_after_it_ran(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, "", true);
    h.v.simulate_input("a");
    h.pending();
    h.advance(50);
    h.no_request();
    h.owner
        .update(&mut h.v, |v, cx| v.flush_pending_command(cx));
    h.frame();
    h.ready();
    assert_eq!(h.requests(), 1);
    h.shutdown();
}
#[gpui::test]
fn no_request_without_a_server_untrusted_or_without_the_capability(cx: &mut TestAppContext) {
    for cause in ["server", "trust", "capability"] {
        let mut h = Harness::new(cx, "", cause != "capability");
        let session = h.owner.update(&mut h.v, |v, _| match cause {
            "server" => v.take_language_server_for_shutdown(),
            "trust" => {
                v.folder_trust = None;
                None
            }
            _ => None,
        });
        h.v.simulate_input("a.");
        h.advance(1000);
        h.no_request();
        if let Some(session) = session {
            runtime().block_on(session.shutdown());
        }
        h.shutdown();
    }
}
#[gpui::test]
fn no_request_in_a_read_only_or_large_document(cx: &mut TestAppContext) {
    for large in [false, true] {
        let mut h = Harness::new(cx, "", true);
        h.owner.update(&mut h.v, |v, _| {
            let doc = v.documents.get_mut(v.documents.active.unwrap()).unwrap();
            if large {
                doc.mode = crate::state::file_policy::FileMode::Large {
                    size_bytes: 21_000_000,
                };
            } else {
                doc.read_only_reason = Some("test read only".into());
            }
        });
        h.v.simulate_input("a.");
        h.advance(1000);
        h.no_request();
        h.shutdown();
    }
}
#[gpui::test]
fn dollar_identifiers_trigger_and_filter(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "", true);
    h.v.simulate_input("$");
    h.advance(50);
    h.ready();
    h.v.simulate_input("va");
    h.ready();
    let list = h.list().unwrap();
    assert_eq!(list.query, "$va");
    assert_eq!(list.payload[list.view[0].item as usize].label, "$value");
    assert_eq!(h.requests(), 1);
    h.shutdown();
}
#[gpui::test]
fn marked_text_sends_no_request_and_does_not_filter(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "", true);
    h.v.simulate_input("a");
    assert_eq!(h.text(), "a");
    h.compose("ế");
    h.advance(1000);
    h.no_request();
    h.v.simulate_input("a");
    h.advance(50);
    h.ready();
    let list = h.list().unwrap();
    h.compose("beta");
    h.advance(1000);
    let after = h.list().unwrap();
    assert_eq!(after.query, list.query);
    assert_eq!(after.view, list.view);
    assert_eq!(h.requests(), 1);
    h.shutdown();
}
#[gpui::test]
fn committing_a_composition_by_insert_text_is_noted_once(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "", true);
    h.v.simulate_input("a");
    assert_eq!(h.text(), "a");
    h.compose("ế");
    let count = completion::NOTE_CALLS.with(|n| n.get());
    h.v.simulate_input("ê");
    assert_eq!(completion::NOTE_CALLS.with(|n| n.get()), count + 1);
    h.advance(50);
    h.ready();
    assert_eq!(h.requests(), 1);
    h.shutdown();
}
fn commit_without_note(cx: &mut TestAppContext, cause: &str) {
    let mut h = Harness::new(cx, "", true);
    h.v.simulate_input("a");
    assert_eq!(h.text(), "a");
    h.compose("ế");
    if cause == "click" {
        let area = h.owner.read_with(&h.v, |v, _| v.input.bounds.unwrap().1);
        h.v.simulate_click(area.center(), Default::default());
    } else {
        h.v.update(|w, app| h.owner.update(app, |v, cx| v.unmark_text(w, cx)));
    }
    h.advance(1000);
    h.no_request();
    assert!(!h.shown());
    assert_eq!(h.text(), "aế");
    if cause == "click" {
        // A queued plain commit and a click in the same frame also have distinct origins.
        h.caret(0);
        h.v.update(|w, app| w.dispatch_keystroke(gpui::Keystroke::parse("a").unwrap(), app));
        let area = h.owner.read_with(&h.v, |v, _| v.input.bounds.unwrap().1);
        h.v.simulate_click(area.center(), Default::default());
        h.advance(1000);
        h.no_request();
    }
    h.shutdown();
}
#[gpui::test]
fn unmark_text_commit_never_opens_the_popup(cx: &mut TestAppContext) {
    commit_without_note(cx, "unmark");
}
#[gpui::test]
fn a_click_commit_never_opens_the_popup(cx: &mut TestAppContext) {
    commit_without_note(cx, "click");
}
#[gpui::test]
fn a_delay_armed_before_marking_never_fires_after_unmark(cx: &mut TestAppContext) {
    commit_without_note(cx, "armed");
}
#[gpui::test]
fn an_open_popup_keeps_rows_and_selection_during_a_composition(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "", true);
    h.v.simulate_input("a");
    h.open();
    h.owner.update(&mut h.v, |v, _| {
        v.documents
            .get_mut(v.documents.active.unwrap())
            .unwrap()
            .completion
            .showing
            .as_mut()
            .unwrap()
            .selected = 1
    });
    let before = h.list().unwrap();
    let anchor =
        h.v.update(|w, app| {
            h.owner
                .read_with(app, |v, cx| v.caret_anchor_rect(before.word_start, w, cx))
        })
        .unwrap();
    h.compose("ế");
    h.advance(1000);
    let after = h.list().unwrap();
    assert_eq!(after.view, before.view);
    assert_eq!(after.selected, 1);
    assert_eq!(after.word_start, before.word_start);
    assert_eq!(
        h.v.update(|w, app| h.owner.read_with(app, |v, cx| v.caret_anchor_rect(
            after.word_start,
            w,
            cx
        )))
        .unwrap(),
        anchor
    );
    h.shutdown();
}
#[gpui::test]
fn an_answer_arriving_during_a_composition_is_not_adopted(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "", true);
    h.mode("hold");
    h.v.simulate_input("a");
    h.advance(50);
    h.until(|v| {
        v.documents
            .active()
            .unwrap()
            .completion
            .requesting
            .is_some()
    });
    h.compose("ế");
    std::fs::write(h.fixture.log.with_extension("jsonl.release"), "").unwrap();
    h.until(|v| {
        v.documents
            .active()
            .unwrap()
            .completion
            .requesting
            .is_none()
    });
    assert!(!h.shown());
    h.shutdown();
}
#[gpui::test]
fn backspace_reconstruction_keeps_the_popup_and_filters_on_the_rebuilt_word(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, "", true);
    h.v.simulate_input("e");
    h.open();
    let id = h.list().unwrap().id;
    h.v.update(|w, app| {
        w.dispatch_keystroke(gpui::Keystroke::parse("backspace").unwrap(), app);
        // Native insertText follows the reconstruction Backspace before the frame.
        h.owner
            .update(app, |v, cx| v.replace_text_in_range(None, "ê", w, cx));
    });
    h.ready();
    assert_eq!(h.text(), "ê");
    assert_eq!(h.list().unwrap().id, id);
    assert_eq!(h.list().unwrap().query, "ê");
    assert_eq!(h.requests(), 1);
    h.shutdown();
}
#[gpui::test]
fn english_identifiers_with_the_input_method_on_reach_the_document_unchanged(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, "", true);
    h.v.simulate_input("a");
    assert_eq!(h.text(), "a");
    h.compose("l");
    h.v.simulate_input("l");
    h.v.simulate_input("pha");
    assert_eq!(h.text(), "alpha");
    h.advance(50);
    h.ready();
    assert_eq!(h.list().unwrap().query, "alpha");
    h.shutdown();
}
#[gpui::test]
fn decomposed_vietnamese_is_one_query_grapheme(cx: &mut TestAppContext) {
    use unicode_segmentation::UnicodeSegmentation;
    let mut h = Harness::new(cx, "", true);
    h.v.simulate_input("e");
    assert_eq!(h.text(), "e");
    h.v.simulate_keystrokes("cmd-a");
    h.compose("e\u{302}\u{301}");
    h.v.simulate_input("e\u{302}\u{301}");
    h.advance(50);
    h.ready();
    let query = h.list().unwrap().query;
    assert_eq!(query, "e\u{302}\u{301}");
    assert_eq!(query.graphemes(true).count(), 1);
    h.shutdown();
}
#[gpui::test]
fn typing_more_filters_without_a_request(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "", true);
    h.v.simulate_input("a");
    h.open();
    let before = h.list().unwrap();
    h.v.simulate_input("lp");
    h.until(|v| {
        v.documents
            .active()
            .unwrap()
            .completion
            .showing
            .as_ref()
            .is_some_and(|l| l.query == "alp" && l.view.len() == 2)
    });
    assert_eq!(h.list().unwrap().id, before.id);
    assert_eq!(h.requests(), 1);
    h.shutdown();
}
#[gpui::test]
fn an_incomplete_list_re_requests_and_only_the_latest_applies(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "", true);
    h.answer(true, &["alpha"]);
    h.v.simulate_input("a");
    h.open();
    h.mode("hold");
    h.v.simulate_input("l");
    h.frame();
    h.until(|v| {
        v.documents
            .active()
            .unwrap()
            .completion
            .requesting
            .is_some()
    });
    h.mode("normal");
    h.answer(false, &["alpine"]);
    h.v.simulate_input("p");
    h.until(|v| {
        v.documents
            .active()
            .unwrap()
            .completion
            .showing
            .as_ref()
            .is_some_and(|l| l.payload[0].label == "alpine")
    });
    std::fs::write(h.fixture.log.with_extension("jsonl.release"), "").unwrap();
    h.frame();
    assert_eq!(h.list().unwrap().payload[0].label, "alpine");
    assert_eq!(h.requests(), 3);
    h.shutdown();
}
fn edit_before_word(h: &mut Harness, text: &str) {
    h.owner.update(&mut h.v, |v, _| {
        let doc = v.documents.get_mut(v.documents.active.unwrap()).unwrap();
        let before = doc.selections.clone();
        let mut after = before.clone();
        for s in &mut after.selections {
            s.anchor += text.len();
            s.head += text.len();
        }
        doc.apply(
            &tempest_text::Transaction::new(
                vec![tempest_text::Change::new(0..0, text)],
                before,
                after,
            ),
            tempest_text::EditKind::Isolated,
            Duration::ZERO,
        )
        .unwrap();
    });
    h.frame();
}
#[gpui::test]
fn a_displaced_list_is_re_requested(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "x ", true);
    h.caret(2);
    h.v.simulate_input("a");
    h.open();
    let id = h.list().unwrap().id;
    edit_before_word(&mut h, "//\n");
    h.until(|v| {
        v.documents
            .active()
            .unwrap()
            .completion
            .showing
            .as_ref()
            .is_some_and(|l| l.id != id && !l.displaced)
    });
    assert_eq!(h.requests(), 2);
    h.shutdown();
}
#[gpui::test]
fn a_slow_answer_is_mapped_to_the_typed_ahead_word(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "", true);
    h.mode("hold");
    h.v.simulate_input("a");
    h.advance(50);
    h.until(|v| {
        v.documents
            .active()
            .unwrap()
            .completion
            .requesting
            .is_some()
    });
    h.v.simulate_input("lp");
    std::fs::write(h.fixture.log.with_extension("jsonl.release"), "").unwrap();
    h.ready();
    assert_eq!(h.list().unwrap().query, "alp");
    assert_eq!(h.list().unwrap().view.len(), 2);
    assert_eq!(h.requests(), 1);
    h.shutdown();
}
#[gpui::test]
fn a_new_trigger_character_with_a_complete_list_requests_a_fresh_list(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "obj", true);
    h.caret(3);
    h.v.simulate_input(".");
    h.ready();
    let id = h.list().unwrap().id;
    h.v.simulate_input("member.");
    h.until(|v| {
        v.documents
            .active()
            .unwrap()
            .completion
            .showing
            .as_ref()
            .is_some_and(|l| l.id != id)
    });
    assert_eq!(h.text(), "obj.member.");
    assert_eq!(h.requests(), 2);
    h.shutdown();
}
fn close_cause(cx: &mut TestAppContext, cause: &str) {
    let mut h = Harness::new(cx, "x ", true);
    h.caret(2);
    h.v.simulate_input("a");
    h.open();
    match cause {
        "word" => h.caret(0),
        "other" => h.v.simulate_input(" "),
        "delete" => h.v.simulate_keystrokes("backspace"),
        "focus" => h.v.simulate_keystrokes("cmd-f"),
        "picker" => h.v.simulate_keystrokes("cmd-shift-p"),
        "server" => h.owner.update(&mut h.v, |v, cx| {
            let epoch = v.lsp_epoch;
            v.receive_language_event(
                epoch,
                crate::state::lsp::Event::State {
                    server: tempest_lsp::lifecycle::ServerId(1),
                    state: tempest_lsp::lifecycle::State::Starting,
                    connection: None,
                },
                cx,
            );
        }),
        "restart" => h.owner.update(&mut h.v, |v, cx| {
            assert!(v.restart_language_server(cx));
        }),
        _ => unreachable!(),
    }
    h.frame();
    assert!(!h.shown(), "{cause}");
    h.shutdown();
}
#[gpui::test]
fn leaving_the_word_closes(cx: &mut TestAppContext) {
    close_cause(cx, "word");
}
#[gpui::test]
fn a_non_identifier_character_closes(cx: &mut TestAppContext) {
    close_cause(cx, "other");
}
#[gpui::test]
fn deleting_the_query_closes(cx: &mut TestAppContext) {
    close_cause(cx, "delete");
}
#[gpui::test]
fn idle_completion_closes_only_the_owner_once_with_many_tabs(cx: &mut TestAppContext) {
    let mut h = Harness::with_resolve(cx, "a", true, false);
    h.owner.update(&mut h.v, |v, _| {
        let original = v.documents.active.unwrap();
        for index in 0..64 {
            v.documents
                .request_open(h.fixture.root.join(format!("extra-{index}.ts")), None);
        }
        v.documents.switch(original);
        assert_eq!(v.documents.tabs.len(), 65);
    });
    h.caret(1);
    h.open();
    let before = completion::CLOSE_CALLS.with(|count| count.get());
    h.v.simulate_keystrokes("cmd-f");
    h.frame();
    assert!(!h.shown());
    assert_eq!(
        completion::CLOSE_CALLS.with(|count| count.get()),
        before + 1
    );
    for _ in 0..20 {
        h.frame();
    }
    assert_eq!(
        completion::CLOSE_CALLS.with(|count| count.get()),
        before + 1
    );
    h.shutdown();
}
#[gpui::test]
fn focus_loss_closes(cx: &mut TestAppContext) {
    close_cause(cx, "focus");
}
#[gpui::test]
fn opening_a_picker_closes(cx: &mut TestAppContext) {
    close_cause(cx, "picker");
}
#[gpui::test]
fn server_stop_closes(cx: &mut TestAppContext) {
    close_cause(cx, "server");
}
#[gpui::test]
fn restart_closes(cx: &mut TestAppContext) {
    close_cause(cx, "restart");
}
#[gpui::test]
fn auto_off_closes_only_an_automatic_popup(cx: &mut TestAppContext) {
    for manual in [false, true] {
        let mut h = Harness::new(cx, "", true);
        h.v.simulate_input("a");
        if manual {
            h.open();
        } else {
            h.advance(50);
            h.ready();
        }
        h.owner
            .update(&mut h.v, |v, _| v.settings.completion_auto = false);
        h.frame();
        assert_eq!(h.shown(), manual);
        h.shutdown();
    }
}
#[gpui::test]
fn leaving_the_document_closes(cx: &mut TestAppContext) {
    for cause in ["tab", "switcher", "quick-open", "close", "jump"] {
        let mut h = Harness::new(cx, "a", true);
        let first = h.owner.read_with(&h.v, |v, _| v.documents.active.unwrap());
        let other = h.fixture.root.join("b.ts");
        std::fs::write(&other, "other").unwrap();
        h.owner
            .update(&mut h.v, |v, cx| v.open_document(other.clone(), cx));
        h.until(|v| {
            v.documents
                .active()
                .is_some_and(|d| d.name() == "b.ts" && d.buffer.is_some())
        });
        let second = h.owner.read_with(&h.v, |v, _| v.documents.active.unwrap());
        h.v.update(|w, app| h.owner.update(app, |v, cx| v.switch_document(first, w, cx)));
        h.caret(1);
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
        assert!(!h.shown(), "{cause}");
        h.shutdown();
    }
}
#[gpui::test]
fn several_carets_keep_the_popup_at_the_primary(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "a\na\na", true);
    h.owner.update(&mut h.v, |v, _| {
        v.documents
            .get_mut(v.documents.active.unwrap())
            .unwrap()
            .selections = tempest_text::SelectionSet {
            selections: vec![
                tempest_text::Selection::caret(3),
                tempest_text::Selection::caret(1),
                tempest_text::Selection::caret(5),
            ],
        }
    });
    h.open();
    let list = h.list().unwrap();
    assert_eq!(list.word_start, 2);
    assert_eq!(list.origin_caret, 3);
    assert_eq!(h.requests(), 1);
    h.shutdown();
}

impl Harness {
    fn items(&self, items: serde_json::Value) {
        std::fs::write(
            self.fixture.log.with_extension("jsonl.answer"),
            items.to_string(),
        )
        .unwrap();
    }
    fn popup_bounds(&mut self) -> gpui::Bounds<gpui::Pixels> {
        self.frame();
        self.v
            .debug_bounds("completion-popup")
            .expect("painted completion popup")
    }
    fn anchor(&mut self) -> (crate::state::tooltip::Rect, crate::state::tooltip::Rect) {
        self.v.update(|window, app| {
            self.owner.read_with(app, |v, cx| {
                v.caret_anchor_rect(
                    v.documents
                        .active()
                        .unwrap()
                        .completion
                        .showing
                        .as_ref()
                        .unwrap()
                        .word_start,
                    window,
                    cx,
                )
                .unwrap()
            })
        })
    }
    fn signature(&mut self) {
        self.owner.update(&mut self.v, |v, cx| {
            let connection = v.lsp_status.connection.as_mut().unwrap();
            std::sync::Arc::make_mut(&mut connection.capabilities).signature_help =
                Some(tempest_lsp::capabilities::SignatureOptions {
                    trigger: vec!['('],
                    retrigger: vec![','],
                });
            let current = v.signature_current().unwrap();
            let ticket = v.signature.slot.begin(&current);
            let help = std::sync::Arc::new(tempest_lsp::signature::Help {
                signatures: vec![tempest_lsp::signature::Signature {
                    label: "f(value: string)".into(),
                    documentation: None,
                    parameters: vec![],
                    active_parameter: None,
                }],
                active_signature: 0,
                active_parameter: None,
                raw: serde_json::Value::Null,
            });
            v.signature.seen = Some(current);
            v.signature.showing = Some(crate::state::signature::Showing {
                ticket,
                label: crate::state::signature::label_layout(&help),
                help,
                parameter: Default::default(),
                documentation: Default::default(),
            });
            cx.notify();
        });
        self.frame();
    }
    fn middle(cx: &mut TestAppContext, resolve: bool) -> Self {
        let mut h = Self::with_resolve(cx, &"line\n".repeat(100), true, resolve);
        h.caret(60);
        h.open();
        h
    }
    fn docs(&mut self, text: &str) {
        self.owner.update(&mut self.v, |v, cx| {
            let list = v
                .documents
                .active()
                .unwrap()
                .completion
                .showing
                .as_ref()
                .unwrap();
            let identity = completion::ItemIdentity {
                list: list.id,
                index: list.view[list.selected].item,
            };
            let answer = completion::ResolvedAnswer {
                version: v.documents.active().unwrap().version,
                identity,
                text: None,
                detail: Some("f(value: string): void".into()),
                documentation: Some(tempest_lsp::hover::Markup {
                    kind: tempest_lsp::hover::MarkupKind::Markdown,
                    text: text.into(),
                }),
                edit_text: None,
                edit_range: None,
                additional: completion::Additional::Valid(vec![]),
            };
            v.documents
                .active
                .and_then(|id| v.documents.get_mut(id))
                .unwrap()
                .completion
                .showing
                .as_mut()
                .unwrap()
                .resolve
                .insert(identity.index, completion::ResolveState::Resolved(answer));
            cx.notify();
        });
        self.until(|v| v.completion_ui.documentation.is_some());
        self.frame();
    }
}

#[gpui::test]
fn popup_sits_below_the_line_with_the_label_at_the_word_start(cx: &mut TestAppContext) {
    let mut h = Harness::with_resolve(cx, "\n\nal", true, false);
    h.caret(4);
    h.open();
    let b = h.popup_bounds();
    let (anchor, _) = h.anchor();
    let label = h.v.debug_bounds("completion-label-0").unwrap();
    let a = ThemeAdapter::new(Appearance::Dark);
    assert_eq!(
        f32::from(b.top()),
        anchor.y + anchor.height + a.scales.metric.anchored_gap
    );
    h.v.update(|window, _| {
        assert_eq!(
            label.left(),
            window.pixel_snap(crate::theme_adapter::length(anchor.x))
        )
    });
    h.shutdown();
}
#[gpui::test]
fn presentation_completion_popup_uses_the_scaled_caret_row(cx: &mut TestAppContext) {
    let mut h = Harness::with_resolve(cx, "\n\nal", true, false);
    h.v.update(|window, app| {
        h.owner.update(app, |view, cx| {
            view.skip_native_view_mode();
            view.set_view_mode(crate::state::view_mode::ViewMode::Presentation, window, cx);
        });
    });
    h.caret(4);
    h.open();
    let popup = h.popup_bounds();
    let (anchor, _) = h.anchor();
    h.owner.read_with(&h.v, |view, app| {
        let scales = &view.editor_theme(app).scales;
        let line = scales.typography.code_md.line;
        let (_, editor) = view.input.bounds.unwrap();
        assert_ne!(
            line,
            app.global::<ThemeAdapter>().scales.typography.code_md.line
        );
        assert_eq!(
            anchor.y,
            editor.top().as_f32() + scales.space.step_1 + 2. * line
        );
        assert_eq!(anchor.height, line);
        assert_eq!(
            popup.top().as_f32(),
            anchor.y + line + scales.metric.anchored_gap
        );
    });
    h.shutdown();
}

#[gpui::test]
fn completion_and_signature_help_show_together(cx: &mut TestAppContext) {
    let mut h = Harness::middle(cx, false);
    h.signature();
    let b = h.popup_bounds();
    let sig = h.v.debug_bounds("signature-help").unwrap();
    let (anchor, _) = h.anchor();
    assert!(f32::from(sig.bottom()) <= anchor.y);
    assert!(f32::from(b.top()) >= anchor.y + anchor.height);
    h.shutdown();
}
#[gpui::test]
fn signature_below_on_the_first_visible_line_is_hidden_while_completion_overlaps_it(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::with_resolve(cx, "a", true, false);
    h.open();
    h.signature();
    assert!(h.v.debug_bounds("completion-popup").is_some());
    assert!(h.v.debug_bounds("signature-help").is_none());
    assert!(
        h.owner
            .read_with(&h.v, |v, _| v.signature.showing.is_some())
    );
    h.shutdown();
}
#[gpui::test]
fn popup_flips_above_near_the_bottom_and_hides_signature_help(cx: &mut TestAppContext) {
    let mut h = Harness::with_resolve(cx, &"line\n".repeat(200), true, false);
    h.caret(950);
    h.open();
    h.signature();
    let b = h.popup_bounds();
    let (anchor, _) = h.anchor();
    assert!(f32::from(b.bottom()) <= anchor.y);
    assert!(h.v.debug_bounds("signature-help").is_none());
    h.shutdown();
}
#[gpui::test]
fn a_short_editor_with_the_find_bar_open_never_overlaps_the_two(cx: &mut TestAppContext) {
    use crate::theme_adapter::length;
    let mut h = Harness::with_resolve(cx, &"line\n".repeat(100), true, false);
    h.v.simulate_resize(gpui::size(length(800.), length(380.)));
    h.v.update(|w, app| {
        h.owner.update(app, |v, cx| {
            v.open_find(w, cx);
            v.focus_editor(w, cx);
        })
    });
    h.caret(30);
    h.open();
    h.signature();
    let b = h.popup_bounds();
    if let Some(sig) = h.v.debug_bounds("signature-help") {
        assert!(!b.intersects(&sig));
    }
    let (anchor, _) = h.anchor();
    assert!(f32::from(b.bottom()) <= anchor.y || f32::from(b.top()) >= anchor.y + anchor.height);
    h.shutdown();
}
#[gpui::test]
fn signature_help_returns_when_completion_closes(cx: &mut TestAppContext) {
    let mut h = Harness::with_resolve(cx, "", true, false);
    h.open();
    h.signature();
    assert!(h.v.debug_bounds("signature-help").is_none());
    h.owner.update(&mut h.v, |v, cx| {
        v.close_completion();
        cx.notify();
    });
    h.frame();
    assert!(h.v.debug_bounds("completion-popup").is_none());
    assert!(h.v.debug_bounds("signature-help").is_some());
    h.shutdown();
}
#[gpui::test]
fn the_documentation_panel_opening_hides_an_overlapping_signature_in_the_same_frame(
    cx: &mut TestAppContext,
) {
    use crate::theme_adapter::length;
    let query = "a".repeat(75);
    let text = format!("{}{query}", "line\n".repeat(100));
    let mut h = Harness::with_resolve(cx, &text, true, false);
    h.v.simulate_resize(gpui::size(length(1800.), length(650.)));
    h.answer(false, &[&format!("{query}b")]);
    h.caret(text.len());
    h.open();
    h.signature();
    assert!(
        h.v.debug_bounds("signature-help").is_some(),
        "signature must paint before the panel opens"
    );
    crate::anchored::PAINTED_CARET_OVERLAYS.with(|frames| frames.borrow_mut().clear());
    h.owner.update(&mut h.v, |v, cx| {
        let list = v
            .documents
            .active()
            .unwrap()
            .completion
            .showing
            .as_ref()
            .unwrap();
        let identity = completion::ItemIdentity {
            list: list.id,
            index: list.view[list.selected].item,
        };
        let answer = completion::ResolvedAnswer {
            version: v.documents.active().unwrap().version,
            identity,
            text: None,
            detail: Some("resolved detail".into()),
            documentation: None,
            edit_text: None,
            edit_range: None,
            additional: completion::Additional::Valid(vec![]),
        };
        v.completion_ui.resolved_view = Some((identity, std::sync::Arc::new(answer.clone())));
        v.documents
            .active
            .and_then(|id| v.documents.get_mut(id))
            .unwrap()
            .completion
            .showing
            .as_mut()
            .unwrap()
            .resolve
            .insert(identity.index, completion::ResolveState::Resolved(answer));
        cx.notify();
    });
    h.v.update(|w, app| w.simulate_next_frame(app));
    assert!(h.v.debug_bounds("completion-documentation").is_some());
    assert!(
        h.v.debug_bounds("signature-help").is_none(),
        "the first panel frame must hide the overlapping signature"
    );
    assert!(
        h.owner
            .read_with(&h.v, |v, _| v.signature.showing.is_some())
    );
    crate::anchored::PAINTED_CARET_OVERLAYS.with(|frames| {
        let frames = frames.borrow();
        let first = frames
            .iter()
            .find(|frame| frame.documentation.is_some())
            .expect("a documentation frame actually painted");
        eprintln!("first painted documentation frame: {first:?}");
        let doc = first.documentation.unwrap();
        let sig = first.signature_bounds.unwrap();
        assert!(
            sig.x < doc.x + doc.width
                && doc.x < sig.x + sig.width
                && sig.y < doc.y + doc.height
                && doc.y < sig.y + sig.height,
            "the first-frame signature candidate must intersect documentation"
        );
        assert!(first.completion.is_some());
        assert!(
            !first.signature,
            "the first documentation paint must already suppress its overlapping signature"
        );
    });
    h.shutdown();
}

#[gpui::test]
fn matched_graphemes_use_picker_match(cx: &mut TestAppContext) {
    let mut h = Harness::with_resolve(cx, "al", true, false);
    h.caret(2);
    h.open();
    crate::completion::ROW_RUNS.with(|r| r.borrow_mut().clear());
    h.frame();
    let a = ThemeAdapter::new(Appearance::Dark);
    crate::completion::ROW_RUNS.with(|r| {
        let r = r.borrow();
        let (_, runs, _) = r.iter().find(|r| r.0 == 0).unwrap();
        assert!(runs.iter().take(2).all(|r| r.color
            == crate::theme_adapter::color(a.theme.color.picker_match)
            && r.font.weight == gpui::FontWeight::SEMIBOLD));
    });
    h.shutdown();
}
#[gpui::test]
fn the_selected_row_uses_text_secondary_for_its_details(cx: &mut TestAppContext) {
    let mut h = Harness::with_resolve(cx, "", true, false);
    h.items(
        serde_json::json!([{"label":"alpha","labelDetails":{"detail":"()"},"detail":"string"}]),
    );
    h.open();
    crate::completion::ROW_RUNS.with(|r| r.borrow_mut().clear());
    h.frame();
    crate::completion::ROW_RUNS.with(|r| {
        assert!(r.borrow().iter().all(|(_, _, ink)| {
            *ink == ThemeAdapter::new(Appearance::Dark)
                .theme
                .color
                .text_secondary
        }))
    });
    h.shutdown();
}
#[gpui::test]
fn a_deprecated_row_is_struck_through(cx: &mut TestAppContext) {
    let mut h = Harness::with_resolve(cx, "", true, false);
    h.items(serde_json::json!([{"label":"alpha","deprecated":true},{"label":"beta","tags":[1]}]));
    h.open();
    crate::completion::ROW_RUNS.with(|r| r.borrow_mut().clear());
    h.frame();
    crate::completion::ROW_RUNS.with(|r| {
        assert!(
            r.borrow()
                .iter()
                .flat_map(|(_, runs, _)| runs)
                .all(|r| r.strikethrough.is_some_and(|s| s.color == Some(r.color)))
        )
    });
    h.shutdown();
}
#[gpui::test]
fn a_long_label_ends_in_an_ellipsis(cx: &mut TestAppContext) {
    let mut h = Harness::with_resolve(cx, "", true, false);
    h.items(serde_json::json!([{"label":"very_long_label".repeat(30),"detail":"detail"}]));
    h.open();
    let b = h.popup_bounds();
    let label = h.v.debug_bounds("completion-label-0").unwrap();
    let detail = h.v.debug_bounds("completion-detail-0").unwrap();
    assert_eq!(
        f32::from(b.size.width),
        ThemeAdapter::new(Appearance::Dark)
            .scales
            .metric
            .completion_width_max
    );
    assert!(label.right() < detail.left());
    assert!(label.size.width < b.size.width);
    crate::completion::ROW_LAYOUTS.with(|layouts| {
        assert!(
            layouts
                .borrow()
                .iter()
                .rev()
                .find(|(row, _)| *row == 0)
                .unwrap()
                .1
                .text()
                .ends_with('…')
        )
    });
    h.shutdown();
}
#[gpui::test]
fn the_detail_is_at_most_half_the_widest_list(cx: &mut TestAppContext) {
    let mut h = Harness::with_resolve(cx, "", true, false);
    h.items(serde_json::json!([{"label":"alpha","detail":"detail".repeat(100)}]));
    h.open();
    h.frame();
    let detail = h.v.debug_bounds("completion-detail-0").unwrap();
    assert!(
        f32::from(detail.size.width)
            <= ThemeAdapter::new(Appearance::Dark)
                .scales
                .metric
                .completion_width_max
                / 2.
    );
    h.shutdown();
}

#[cfg(target_os = "macos")]
#[test]
fn a_long_label_is_not_cut_when_a_shorter_row_has_the_widest_detail() {
    let mut cx = crate::test_support::native_text_context();
    let mut h = Harness::with_resolve(&mut cx, "", true, false);
    h.items(serde_json::json!([
        {"label":".instanceof","detail":"d".repeat(27)},
        {"label":"x","detail":"d".repeat(60)}
    ]));
    h.open();
    crate::completion::ROW_LAYOUTS.with_borrow_mut(Vec::clear);
    h.frame();
    assert!(
        f32::from(h.popup_bounds().size.width)
            < ThemeAdapter::new(Appearance::Dark)
                .scales
                .metric
                .completion_width_max
    );
    let list = h.list().unwrap();
    let row = list
        .view
        .iter()
        .position(|row| list.payload[row.item as usize].label == ".instanceof")
        .unwrap();
    crate::completion::ROW_LAYOUTS.with_borrow(|layouts| {
        let (_, layout) = layouts
            .iter()
            .rev()
            .find(|(index, _)| *index == row)
            .unwrap();
        assert_eq!(layout.text(), ".instanceof");
    });
    h.shutdown();
}

#[cfg(target_os = "macos")]
#[test]
fn popup_width_keeps_the_widest_capped_row_label_uncut() {
    let label = "c".repeat(20);
    assert_popup_label_uncut(
        serde_json::json!([
            {"label":"x","detail":"d".repeat(60)},
            {"label":"b".repeat(23)},
            {"label":label,"detail":"e".repeat(25)}
        ]),
        &label,
    );
}

#[cfg(target_os = "macos")]
#[test]
fn popup_width_keeps_instanceof_uncut_with_three_candidates() {
    assert_popup_label_uncut(
        serde_json::json!([
            {"label":".instanceof","detail":"d".repeat(27)},
            {"label":"x","detail":"d".repeat(38)},
            {"label":"cccccccccccc"}
        ]),
        ".instanceof",
    );
}

#[cfg(target_os = "macos")]
fn assert_popup_label_uncut(items: serde_json::Value, label: &str) {
    let mut cx = crate::test_support::native_text_context();
    let mut h = Harness::with_resolve(&mut cx, "", true, false);
    h.items(items);
    h.open();
    crate::completion::ROW_LAYOUTS.with_borrow_mut(Vec::clear);
    h.frame();
    let list = h.list().unwrap();
    let row = list
        .view
        .iter()
        .position(|row| list.payload[row.item as usize].label == label)
        .unwrap();
    crate::completion::ROW_LAYOUTS.with_borrow(|layouts| {
        let (_, layout) = layouts
            .iter()
            .rev()
            .find(|(index, _)| *index == row)
            .unwrap();
        assert_eq!(layout.text(), label);
    });
    h.shutdown();
}

#[cfg(target_os = "macos")]
#[test]
fn popup_width_uses_each_rows_own_label_and_detail() {
    use crate::theme_adapter::{color, length};

    let mut cx = crate::test_support::native_text_context();
    let mut h = Harness::with_resolve(&mut cx, "", true, false);
    let long_label = "a".repeat(23);
    let long_detail = "d".repeat(60);
    let chrome_width = h.v.update(|window, app| {
        let editor = h.owner.read(app).hover_editor_area().unwrap();
        window.viewport_size().width - length(editor.width)
    });
    h.v.simulate_resize(gpui::size(chrome_width + length(750.), length(900.)));
    h.items(serde_json::json!([
        {"label":"x","detail":long_detail},
        {"label":long_label}
    ]));
    h.open();
    h.docs("documentation");
    assert_eq!(h.anchor().1.width, 750.);
    let list = h.popup_bounds();
    let panel = h.v.debug_bounds("completion-documentation").unwrap();
    let expected = h.v.update(|window, app| {
        let a = app.global::<ThemeAdapter>();
        let s = &a.scales;
        let style = &s.typography.code_sm;
        let measure = |text: &str| {
            window
                .text_system()
                .shape_line(
                    text.to_owned().into(),
                    length(style.size),
                    &[gpui::TextRun {
                        len: text.len(),
                        font: a.font(true, style, false),
                        color: color(a.theme.color.text_primary),
                        ..Default::default()
                    }],
                    None,
                )
                .width
                .as_f32()
                .ceil()
        };
        let capped_detail = measure(&long_detail).min(s.metric.completion_width_max / 2.);
        let widest_row = (measure("x") + capped_detail).max(measure(&long_label));
        let ring = a.theme.shadow.popover.ring.width;
        let chrome = 2. * (s.metric.menu_inset + ring)
            + s.metric.completion_kind_icon
            + s.space.step_1_5
            + s.metric.scrollbar_width;
        length(
            (widest_row + s.metric.completion_detail_gap + chrome)
                .clamp(s.metric.completion_width_min, s.metric.completion_width_max),
        )
    });
    assert_eq!(
        (list.size.width, panel.left() >= list.right()),
        (expected, true),
        "the list fits its widest actual row and leaves room beside it for documentation"
    );
    h.shutdown();
}

#[cfg(target_os = "macos")]
#[test]
fn popup_width_leaves_room_for_the_gap_even_without_detail() {
    let mut cx = crate::test_support::native_text_context();
    let mut h = Harness::with_resolve(&mut cx, "", true, false);
    let label = "a".repeat(32);
    h.items(serde_json::json!([{"label":label}]));
    h.open();
    crate::completion::ROW_LAYOUTS.with_borrow_mut(Vec::clear);
    h.frame();
    crate::completion::ROW_LAYOUTS.with_borrow(|layouts| {
        let (_, layout) = layouts.iter().rev().find(|(index, _)| *index == 0).unwrap();
        assert_eq!(layout.text(), label);
    });
    h.shutdown();
}

#[gpui::test]
fn unchanged_renders_reuse_the_widest_row_for_each_ranked_view(cx: &mut TestAppContext) {
    let mut h = Harness::with_resolve(cx, "", true, false);
    h.items(serde_json::json!(
        (0..2000)
            .map(|i| serde_json::json!({
                "label": format!("{}{i:04}", if i < 1000 { "alpha" } else { "other" }),
                "detail": if i == 1999 { "long detail".repeat(20) } else { String::new() }
            }))
            .collect::<Vec<_>>()
    ));
    let before = completion::WIDEST_SCANS.with(|count| count.get());
    h.open();
    assert_eq!(
        completion::WIDEST_SCANS.with(|count| count.get()),
        before + 2000
    );
    assert_eq!(h.list().unwrap().cached_widest(), Some(1999));
    for _ in 0..20 {
        h.frame();
    }
    assert_eq!(
        completion::WIDEST_SCANS.with(|count| count.get()),
        before + 2000
    );
    h.v.simulate_input("al");
    h.until(|v| {
        v.documents
            .active()
            .unwrap()
            .completion
            .showing
            .as_ref()
            .is_some_and(|list| list.query == "al" && list.view.len() == 1000)
    });
    assert_eq!(
        completion::WIDEST_SCANS.with(|count| count.get()),
        before + 3000
    );
    assert!(h.list().unwrap().cached_widest().unwrap() < 1000);
    for _ in 0..20 {
        h.frame();
    }
    assert_eq!(
        completion::WIDEST_SCANS.with(|count| count.get()),
        before + 3000
    );
    let old_list = h.list().unwrap().id;
    h.open();
    assert_ne!(h.list().unwrap().id, old_list);
    assert_eq!(
        completion::WIDEST_SCANS.with(|count| count.get()),
        before + 4000
    );
    h.shutdown();
}
#[gpui::test]
fn only_visible_rows_are_laid_out(cx: &mut TestAppContext) {
    let mut h = Harness::with_resolve(cx, "", true, false);
    let items: Vec<_> = (0..20000)
        .map(|i| serde_json::json!({"label":format!("item{i:05}")}))
        .collect();
    h.items(serde_json::json!(items));
    h.open();
    crate::completion::ROW_RUNS.with(|r| r.borrow_mut().clear());
    h.frame();
    crate::completion::ROW_RUNS.with(|r| {
        let r = r.borrow();
        assert!(!r.is_empty());
        assert!(r.len() <= 24, "shaped {} rows", r.len());
        assert!(r.iter().all(|r| r.0 < 11));
    });
    h.shutdown();
}
#[test]
fn every_completion_kind_maps_to_its_glyph_and_ink() {
    let expected = [
        ("symbol-text", "text.secondary"),
        ("symbol-method", "function"),
        ("symbol-function", "function"),
        ("symbol-method", "function"),
        ("symbol-property", "property"),
        ("symbol-variable", "variable"),
        ("symbol-class", "type"),
        ("symbol-interface", "type"),
        ("symbol-module", "keyword"),
        ("symbol-property", "property"),
        ("symbol-constant", "constant"),
        ("symbol-constant", "constant"),
        ("symbol-enum", "type"),
        ("symbol-keyword", "keyword"),
        ("symbol-snippet", "string"),
        ("symbol-constant", "constant"),
        ("file", "file.default"),
        ("symbol-variable", "variable"),
        ("folder", "folder"),
        ("symbol-constant", "constant"),
        ("symbol-constant", "constant"),
        ("symbol-type", "type"),
        ("symbol-property", "property"),
        ("symbol-keyword", "keyword"),
        ("symbol-type", "type"),
    ];
    for (i, expected) in expected.into_iter().enumerate() {
        assert_eq!(crate::completion::kind_glyph(i as u32 + 1), expected);
    }
    for unknown in [0, 26, u32::MAX] {
        assert_eq!(
            crate::completion::kind_glyph(unknown),
            ("symbol-variable", "variable")
        );
    }
}
#[gpui::test]
fn the_documentation_panel_shows_the_resolved_detail_and_markdown(cx: &mut TestAppContext) {
    let mut h = Harness::middle(cx, false);
    h.docs("**documentation**\n\n```ts\nconst value = 1;\n```\n\n[link](https://example.com)");
    assert!(h.v.debug_bounds("completion-resolved-detail").is_some());
    assert!(h.v.debug_bounds("completion-documentation").is_some());
    h.owner.read_with(&h.v, |v, _| {
        assert!(
            v.completion_ui
                .documentation
                .as_ref()
                .unwrap()
                .blocks
                .iter()
                .any(|b| matches!(b, crate::state::markdown::Block::Code { .. }))
        )
    });
    h.shutdown();
}
#[gpui::test]
fn the_documentation_panel_stacks_under_the_list_without_room_beside_it(cx: &mut TestAppContext) {
    let mut h = Harness::with_resolve(cx, "", true, false);
    h.v.simulate_resize(gpui::size(
        crate::theme_adapter::length(750.),
        crate::theme_adapter::length(900.),
    ));
    h.open();
    h.docs("documentation");
    let list = h.popup_bounds();
    let panel = h.v.debug_bounds("completion-documentation").unwrap();
    assert!(panel.top() >= list.bottom());
    assert_eq!(panel.left(), list.left());
    h.shutdown();
}
#[gpui::test]
fn documentation_is_parsed_off_the_ui_thread(cx: &mut TestAppContext) {
    let source = "# completion parser thread identity\n\n*parsed*";
    let (observed, parsed_on) = std::sync::mpsc::channel();
    *crate::state::markdown::tests::PARSE_OBSERVER
        .lock()
        .unwrap() = Some((source.into(), observed));
    let mut h = Harness::middle(cx, false);
    h.docs(source);
    *crate::state::markdown::tests::PARSE_OBSERVER
        .lock()
        .unwrap() = None;
    assert_ne!(
        parsed_on
            .try_recv()
            .expect("the completion documentation actually parsed"),
        std::thread::current().id()
    );
    h.shutdown();
}
#[gpui::test]
fn documentation_code_is_colored_off_the_ui_thread(cx: &mut TestAppContext) {
    use crate::state::markdown::{Block, tests::COLOR_OBSERVER};
    let code = "const completionColorThread = 42;";
    let (observed, colored_on) = std::sync::mpsc::channel();
    *COLOR_OBSERVER.lock().unwrap() = Some((code.into(), observed));
    let mut h = Harness::middle(cx, false);
    h.docs(&format!("```ts\n{code}\n```"));
    *COLOR_OBSERVER.lock().unwrap() = None;
    assert_ne!(
        colored_on.try_recv().expect("the code block was colored"),
        std::thread::current().id()
    );
    h.owner.read_with(&h.v, |v, _| {
        assert!(v.completion_ui.documentation.as_ref().unwrap().blocks.iter().any(
            |block| matches!(block, Block::Code { text, spans, .. } if text == code && !spans.is_empty())
        ));
    });
    h.shutdown();
}
#[gpui::test]
fn showing_completion_closes_the_caret_hover_card(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "alpha", true);
    h.mode("hold");
    h.owner.update(&mut h.v, |v, cx| {
        assert!(v.trigger_completion(cx));
        v.show_hover(cx);
    });
    std::fs::write(h.fixture.log.with_extension("jsonl.release"), "").unwrap();
    h.ready();
    assert!(
        !h.owner
            .read_with(&h.v, |v, _| v.diagnostic_hover.caret_anchored()
                && v.diagnostic_hover.shown())
    );
    h.shutdown();
}
#[gpui::test]
fn a_mouse_down_inside_the_popup_does_not_move_the_caret(cx: &mut TestAppContext) {
    let mut h = Harness::with_resolve(cx, "", true, false);
    h.open();
    let before = h.owner.read_with(&h.v, |v, _| {
        v.documents.active().unwrap().selections.clone()
    });
    let b = h.popup_bounds();
    h.v.simulate_mouse_down(b.center(), gpui::MouseButton::Left, Default::default());
    h.frame();
    assert_eq!(
        before,
        h.owner.read_with(&h.v, |v, _| v
            .documents
            .active()
            .unwrap()
            .selections
            .clone())
    );
    h.shutdown();
}
#[gpui::test]
fn the_wheel_scrolls_the_list(cx: &mut TestAppContext) {
    let mut h = Harness::with_resolve(cx, "", true, false);
    h.items(serde_json::json!(
        (0..100)
            .map(|i| serde_json::json!({"label":format!("item{i:03}")}))
            .collect::<Vec<_>>()
    ));
    h.open();
    let b = h.popup_bounds();
    h.v.simulate_event(gpui::ScrollWheelEvent {
        source: Default::default(),
        position: b.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(
            crate::theme_adapter::length(0.),
            crate::theme_adapter::length(-100.),
        )),
        modifiers: Default::default(),
        touch_phase: gpui::TouchPhase::Moved,
    });
    h.frame();
    assert!(
        h.owner.read_with(&h.v, |v, _| v
            .completion_ui
            .scroll
            .0
            .borrow()
            .base_handle
            .offset()
            .y)
            < crate::theme_adapter::length(0.)
    );
    h.shutdown();
}
#[gpui::test]
fn the_manual_empty_answer_shows_no_suggestions(cx: &mut TestAppContext) {
    let mut h = Harness::with_resolve(cx, "", true, false);
    h.answer(false, &[]);
    h.owner
        .update(&mut h.v, |v, cx| assert!(v.trigger_completion(cx)));
    h.until(|v| v.documents.active().unwrap().completion.showing.is_some());
    h.frame();
    assert!(h.v.debug_bounds("completion-empty").is_some());
    assert!(h.list().unwrap().view.is_empty());
    h.shutdown();
}

impl Harness {
    fn accept(&mut self) {
        self.v.update(|window, app| {
            self.owner
                .update(app, |v, cx| assert!(v.accept_completion(window, cx)))
        });
        self.v.run_until_parked();
    }
    fn selections(&self) -> tempest_text::SelectionSet {
        self.owner.read_with(&self.v, |v, _| {
            v.documents.active().unwrap().selections.clone()
        })
    }
    fn accepting(&self) -> bool {
        self.owner.read_with(&self.v, |v, _| {
            v.documents.active().unwrap().completion.pending.is_some()
        })
    }
    fn accepts(&self) -> u64 {
        self.owner
            .read_with(&self.v, |v, _| v.completion_ui.accepted)
    }
    fn undo(&mut self) {
        self.v.simulate_keystrokes("cmd-z");
    }
    fn redo(&mut self) {
        self.v.simulate_keystrokes("cmd-shift-z");
    }
    fn held(cx: &mut TestAppContext) -> Self {
        let mut h = Self::new(cx, "a", true);
        h.caret(1);
        h.resolve_mode("hold");
        h.open();
        h.accept();
        h.wait_messages("completionItem/resolve", 1);
        assert!(h.accepting());
        assert_eq!(h.text(), "a");
        assert!(!h.shown());
        h
    }
    fn plain(cx: &mut TestAppContext) -> Self {
        let mut h = Self::with_resolve(cx, "a", true, false);
        h.caret(1);
        h.open();
        h.accept();
        h
    }
    fn point_at(&mut self, byte: usize) -> gpui::Point<gpui::Pixels> {
        self.v.update(|w, app| {
            self.owner.read_with(app, |v, cx| {
                let b = v.documents.active().unwrap().buffer.as_ref().unwrap();
                let offset = b.byte_to_utf16_offset(byte);
                v.input_range_bounds(offset..offset, v.input.bounds.unwrap().1, w, cx)
                    .unwrap()
                    .center()
            })
        })
    }
}
#[gpui::test]
fn accepting_a_plain_item_replaces_the_typed_word(cx: &mut TestAppContext) {
    let mut h = Harness::plain(cx);
    assert_eq!(h.text(), "alpha");
    assert_eq!(h.selections(), tempest_text::SelectionSet::caret(5));
    assert_eq!(h.accepts(), 1);
    h.shutdown();
}
#[gpui::test]
fn completion_accept_respects_the_refactor_reservation(cx: &mut TestAppContext) {
    use crate::refactor::Origin;
    use crate::refactor_test_support::uri;
    use crate::state::refactor::{Sources, resolve};
    use tempest_lsp::{lifecycle::Encoding, workspace_edit};

    let mut h = Harness::with_resolve(cx, "a", true, false);
    h.caret(1);
    h.open();
    assert!(h.shown());
    let old = h.fixture.root.join("a.ts");
    let new = h.fixture.root.join("b.ts");
    let edit = workspace_edit::parse(&serde_json::json!({"documentChanges": [{
        "kind": "rename", "oldUri": uri(&old), "newUri": uri(&new),
    }]}))
    .unwrap();
    let accepted = h.v.update(|window, app| {
        h.owner.update(app, |view, cx| {
            let plan = resolve(
                &edit,
                Encoding::Utf16,
                &Sources::capture(&view.documents, |_| None),
                &h.fixture.root,
            )
            .unwrap();
            let id = view.documents.active.unwrap();
            view.start_refactor(plan, Origin::new("Rename"), cx);
            assert!(view.refactor_document_busy(id));
            view.accept_completion(window, cx)
        })
    });
    h.until(|view| !view.file_operation);
    let text = h.text();
    h.shutdown();
    assert!(!accepted);
    assert_eq!(text, "a");
    assert_eq!(std::fs::read(new).unwrap(), b"a");
}

#[gpui::test]
fn accept_is_one_undo_step(cx: &mut TestAppContext) {
    let mut h = Harness::plain(cx);
    h.undo();
    assert_eq!(h.text(), "a");
    assert_eq!(h.selections(), tempest_text::SelectionSet::caret(1));
    h.redo();
    assert_eq!(h.text(), "alpha");
    h.shutdown();
}
#[gpui::test]
fn accept_notifies_the_platform_once_and_hides_tooltips(cx: &mut TestAppContext) {
    let mut h = Harness::with_resolve(cx, "a", true, false);
    h.caret(1);
    h.open();
    h.owner.update(&mut h.v, |v, cx| {
        v.tooltips = crate::tooltip::TooltipHost::new(0.);
        cx.notify();
    });
    h.frame();
    h.owner.update(&mut h.v, |v, cx| {
        v.hover_tooltip(Some("toolbar-settings"), cx);
        v.tooltips.tick();
        cx.notify();
    });
    h.v.run_until_parked();
    assert!(h.owner.read_with(&h.v, |v, _| v.tooltips.visible()));
    let before = crate::language::SELECTION_NOTIFICATIONS.with(|n| n.get());
    h.accept();
    assert_eq!(
        crate::language::SELECTION_NOTIFICATIONS.with(|n| n.get()),
        before + 1
    );
    h.owner.read_with(&h.v, |v, _| {
        assert!(!v.diagnostic_hover.shown());
        assert!(!v.tooltips.visible());
        assert!(
            v.documents.active().unwrap().viewport.borrow().reveal_caret || v.input.goal.is_none()
        );
    });
    h.shutdown();
}
#[gpui::test]
fn accept_ranges_land_on_grapheme_boundaries(cx: &mut TestAppContext) {
    let mut h = Harness::with_resolve(cx, "e\u{302}\u{301}", true, false);
    h.caret(5);
    h.items(serde_json::json!([{"label":"ếvalue","textEdit":{"range":{"start":{"line":0,"character":1},"end":{"line":0,"character":3}},"newText":"ếvalue"}}]));
    h.open();
    h.accept();
    assert_eq!(h.text(), "ếvalue");
    h.owner.read_with(&h.v, |v, _| {
        let d = v.documents.active().unwrap();
        assert!(
            d.selections
                .selections
                .iter()
                .all(|s| completion::grapheme_boundary(d.buffer.as_ref().unwrap(), s.head))
        );
    });
    h.undo();
    assert_eq!(h.text(), "e\u{302}\u{301}");
    h.shutdown();
}
#[gpui::test]
fn async_answers_never_touch_text_selections_or_history(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "a", true);
    h.caret(1);
    h.resolve_mode("hold");
    let before = h.owner.read_with(&h.v, |v, _| {
        let d = v.documents.active().unwrap();
        (d.selections.clone(), d.version, d.history.version())
    });
    h.open();
    h.wait_messages("completionItem/resolve", 1);
    h.release();
    h.resolved(0);
    assert_eq!(h.text(), "a");
    assert_eq!(
        before,
        h.owner.read_with(&h.v, |v, _| {
            let d = v.documents.active().unwrap();
            (d.selections.clone(), d.version, d.history.version())
        })
    );
    h.shutdown();
}
fn accepted_pair(cx: &mut TestAppContext, on: bool, placeholder: bool) -> Harness {
    let mut h = Harness::with_resolve(cx, "a", true, false);
    h.caret(1);
    h.owner
        .update(&mut h.v, |v, _| v.settings.auto_closing_brackets = on);
    h.items(serde_json::json!([{"label":"alpha","insertText":if placeholder {"alpha(${1:value})$0"}else{"alpha($0)"},"insertTextFormat":2}]));
    h.open();
    h.accept();
    h
}
#[gpui::test]
fn an_inserted_closing_bracket_is_typed_over_with_auto_closing_on(cx: &mut TestAppContext) {
    let mut h = accepted_pair(cx, true, false);
    assert_eq!(h.text(), "alpha()");
    assert_eq!(h.selections(), tempest_text::SelectionSet::caret(6));
    h.v.simulate_input(")");
    assert_eq!(h.text(), "alpha()");
    assert_eq!(h.selections(), tempest_text::SelectionSet::caret(7));
    h.shutdown();
}
#[gpui::test]
fn no_type_over_with_auto_closing_off(cx: &mut TestAppContext) {
    let mut h = accepted_pair(cx, false, false);
    h.v.simulate_input(")");
    assert_eq!(h.text(), "alpha())");
    h.shutdown();
}
#[gpui::test]
fn an_existing_closer_after_the_caret_is_not_duplicated_or_tracked(cx: &mut TestAppContext) {
    let mut h = Harness::with_resolve(cx, "f()", true, false);
    h.caret(2);
    h.items(serde_json::json!([{"label":"value"}]));
    h.open();
    h.accept();
    assert_eq!(h.text(), "f(value)");
    h.v.simulate_input(")");
    assert_eq!(h.text(), "f(value))");
    h.shutdown();
}
#[gpui::test]
fn a_selected_placeholder_is_not_tracked_as_a_pair(cx: &mut TestAppContext) {
    let mut h = accepted_pair(cx, true, true);
    assert_eq!(h.selections().selections[0].range(), 6..11);
    h.v.simulate_input(")");
    assert_eq!(h.text(), "alpha())");
    h.shutdown();
}
#[gpui::test]
fn accepting_during_a_resolve_waits_for_it(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "a", true);
    h.caret(1);
    h.resolve_mode("hold");
    h.resolve_answer(serde_json::json!({"insertText":"alpha($0)","insertTextFormat":2}));
    h.open();
    h.accept();
    assert!(h.accepting());
    assert_eq!(h.text(), "a");
    h.release();
    h.until(|v| v.documents.active().unwrap().completion.pending.is_none());
    assert_eq!(h.text(), "alpha()");
    assert_eq!(h.accepts(), 1);
    assert_eq!(
        h.owner
            .read_with(&h.v, |v, _| v.completion_ui.unresolved_accepts),
        0
    );
    h.shutdown();
}
#[gpui::test]
fn a_first_frame_accept_sends_the_resolve_and_waits(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "a", true);
    h.caret(1);
    h.resolve_mode("hold");
    h.open();
    assert!(!matches!(
        h.resolve_state(0),
        Some(completion::ResolveState::InFlight { .. })
    ));
    h.accept();
    assert!(h.accepting());
    h.wait_messages("completionItem/resolve", 1);
    assert_eq!(h.resolves(), 1);
    assert_eq!(h.text(), "a");
    h.release();
    h.until(|v| v.documents.active().unwrap().completion.pending.is_none());
    assert_eq!(h.text(), "alpha");
    h.shutdown();
}
#[gpui::test]
fn the_wait_ends_after_the_motion_token(cx: &mut TestAppContext) {
    let mut h = Harness::held(cx);
    let wait = ThemeAdapter::new(Appearance::Dark)
        .scales
        .motion
        .completion_accept_wait_ms as u64;
    h.advance(wait - 1);
    assert!(h.accepting());
    assert_eq!(h.text(), "a");
    h.advance(1);
    assert!(!h.accepting());
    assert_eq!(h.text(), "alpha");
    assert_eq!(h.accepts(), 1);
    h.shutdown();
}
#[gpui::test]
fn a_late_resolve_after_the_drain_changes_nothing(cx: &mut TestAppContext) {
    let mut h = Harness::held(cx);
    h.v.simulate_input("!");
    let selections = h.selections();
    h.release();
    // The barrier follows the held response on the real framed transport, then
    // the UI executor observes everything the router delivered before it.
    let router = h.owner.read_with(&h.v, |v, _| {
        v.lsp_status.connection.as_ref().unwrap().router.clone()
    });
    runtime().block_on(async {
        tokio::time::timeout(
            Duration::from_secs(8),
            router.request("test/resolveBarrier", serde_json::json!({})),
        )
        .await
        .unwrap()
        .unwrap();
    });
    h.advance(1000);
    assert_eq!(h.text(), "alpha!");
    assert_eq!(h.selections(), selections);
    assert_eq!(h.accepts(), 1);
    h.undo();
    assert_eq!(h.text(), "alpha");
    h.undo();
    assert_eq!(h.text(), "a");
    h.shutdown();
}
#[gpui::test]
fn a_timer_after_the_drain_changes_nothing(cx: &mut TestAppContext) {
    let mut h = Harness::held(cx);
    h.v.simulate_input("!");
    h.advance(1000);
    assert_eq!(h.text(), "alpha!");
    assert_eq!(h.accepts(), 1);
    h.undo();
    assert_eq!(h.text(), "alpha");
    h.undo();
    assert_eq!(h.text(), "a");
    h.shutdown();
}
#[gpui::test]
fn two_rapid_accepts_apply_once_each_in_order(cx: &mut TestAppContext) {
    let mut h = Harness::held(cx);
    h.answer(false, &["alphabet"]);
    h.owner
        .update(&mut h.v, |v, cx| assert!(v.trigger_completion(cx)));
    h.ready();
    assert_eq!(h.text(), "alpha");
    h.accept();
    assert!(h.accepting());
    h.v.simulate_input("!");
    assert_eq!(h.text(), "alphabet!");
    assert_eq!(h.accepts(), 2);
    h.undo();
    assert_eq!(h.text(), "alphabet");
    h.undo();
    assert_eq!(h.text(), "alpha");
    h.undo();
    assert_eq!(h.text(), "a");
    h.shutdown();
}
#[gpui::test]
fn no_resolve_provider_accepts_at_once(cx: &mut TestAppContext) {
    let mut h = Harness::plain(cx);
    assert!(!h.accepting());
    assert_eq!(h.resolves(), 0);
    assert_eq!(h.text(), "alpha");
    h.shutdown();
}

fn pending_context_menu(cx: &mut TestAppContext, control: bool) {
    let mut h = Harness::held(cx);
    let position = h.point_at(0);
    let button = if control {
        gpui::MouseButton::Left
    } else {
        gpui::MouseButton::Right
    };
    let modifiers = gpui::Modifiers {
        control,
        ..Default::default()
    };
    h.v.simulate_mouse_down(position, button, modifiers);
    assert_eq!(h.text(), "alpha");
    assert!(!h.accepting());
    assert_eq!(h.accepts(), 1);
    assert!(h.owner.read_with(&h.v, |v, _| v.menu.is_some()));
    assert_eq!(h.selections(), tempest_text::SelectionSet::caret(0));
    h.v.simulate_mouse_up(position, button, modifiers);
    h.advance(301);
    assert_eq!(h.text(), "alpha");
    assert_eq!(h.accepts(), 1);
    h.shutdown();
}
#[gpui::test]
fn right_click_accepts_before_opening_the_context_menu(cx: &mut TestAppContext) {
    pending_context_menu(cx, false);
}
#[gpui::test]
fn control_click_accepts_before_opening_the_context_menu(cx: &mut TestAppContext) {
    pending_context_menu(cx, true);
}

fn pending_click_after_accept(cx: &mut TestAppContext, button: gpui::MouseButton) {
    let mut h = Harness::new(cx, "a xyz", true);
    h.caret(1);
    h.resolve_mode("hold");
    h.open();
    h.accept();
    h.wait_messages("completionItem/resolve", 1);
    assert!(h.accepting());
    assert_eq!(h.text(), "a xyz");
    let position = h.point_at(3);
    h.v.simulate_mouse_down(position, button, Default::default());
    assert_eq!(h.text(), "alpha xyz");
    assert!(!h.accepting());
    assert_eq!(h.accepts(), 1);
    assert_eq!(h.selections(), tempest_text::SelectionSet::caret(7));
    assert_eq!(
        h.owner.read_with(&h.v, |v, _| v.menu.is_some()),
        button == gpui::MouseButton::Right
    );
    h.v.simulate_mouse_up(position, button, Default::default());
    h.advance(301);
    assert_eq!(h.selections(), tempest_text::SelectionSet::caret(7));
    assert_eq!(h.accepts(), 1);
    h.shutdown();
}
#[gpui::test]
fn left_click_after_pending_accept_maps_to_the_clicked_text(cx: &mut TestAppContext) {
    pending_click_after_accept(cx, gpui::MouseButton::Left);
}
#[gpui::test]
fn right_click_after_pending_accept_maps_to_the_clicked_text(cx: &mut TestAppContext) {
    pending_click_after_accept(cx, gpui::MouseButton::Right);
}

fn pending_carrier(cx: &mut TestAppContext, cause: &str) {
    let mut h = Harness::held(cx);
    crate::completion::DRAIN_CARRIERS.with(|c| c.borrow_mut().clear());
    match cause {
        "plain" => h.v.update(|w, app| {
            h.owner
                .update(app, |v, cx| v.replace_text_in_range(None, "!", w, cx))
        }),
        "marked" => {
            h.compose("ế");
            assert_eq!(h.text(), "alpha");
            assert!(h.owner.read_with(&h.v, |v, _| v.composition().is_some()));
            h.v.simulate_input("ế");
        }
        "unmark" => {
            h.v.update(|w, app| h.owner.update(app, |v, cx| v.unmark_text(w, cx)))
        }
        "range" => h.v.update(|w, app| {
            h.owner
                .update(app, |v, cx| v.set_selected_text_range(0..0, w, cx))
        }),
        "paste" => h.v.update(|w, app| {
            h.owner.update(app, |v, cx| {
                v.paste(gpui::ClipboardItem::new_string("!".into()), w, cx)
            })
        }),
        "undo" => h.undo(),
        "click" | "alt" | "drag" => {
            let start = h.point_at(0);
            let end = h.point_at(1);
            let modifiers = gpui::Modifiers {
                alt: cause == "alt",
                ..Default::default()
            };
            h.v.simulate_mouse_down(start, gpui::MouseButton::Left, modifiers);
            if cause == "drag" {
                h.v.simulate_mouse_move(end, gpui::MouseButton::Left, modifiers);
            }
            h.v.simulate_mouse_up(
                if cause == "drag" { end } else { start },
                gpui::MouseButton::Left,
                modifiers,
            );
        }
        "escape" => h.v.simulate_keystrokes("escape"),
        "stop" => h.owner.update(&mut h.v, |v, cx| {
            v.receive_language_event(
                v.lsp_epoch,
                crate::state::lsp::Event::State {
                    server: tempest_lsp::lifecycle::ServerId(1),
                    state: tempest_lsp::lifecycle::State::Stopped("held resolve".into()),
                    connection: None,
                },
                cx,
            )
        }),
        "restart" => h
            .owner
            .update(&mut h.v, |v, cx| assert!(v.restart_language_server(cx))),
        _ => unreachable!(),
    }
    h.frame();
    assert!(!h.accepting());
    assert_eq!(h.accepts(), 1);
    let expected = match cause {
        "plain" | "paste" => "alpha!",
        "marked" => "alphaế",
        "undo" => "a",
        _ => "alpha",
    };
    assert_eq!(h.text(), expected, "{cause}");
    let selections = h.selections();
    assert!(!selections.selections.is_empty());
    use tempest_text::{Selection, SelectionSet};
    let expected_selections = match cause {
        "plain" | "paste" => SelectionSet::caret(6),
        "marked" => SelectionSet::caret(8),
        "undo" => SelectionSet::caret(1),
        "range" | "click" => SelectionSet::caret(0),
        "drag" => SelectionSet {
            selections: vec![Selection { anchor: 0, head: 1 }],
        },
        "alt" => SelectionSet {
            selections: vec![Selection::caret(0), Selection::caret(5)],
        },
        _ => SelectionSet::caret(5),
    };
    assert_eq!(selections, expected_selections, "{cause}");
    if matches!(cause, "stop" | "restart") {
        assert_eq!(
            h.owner
                .read_with(&h.v, |v, _| v.completion_ui.unresolved_accepts),
            1
        );
    }
    if cause == "click" {
        assert_eq!(selections, tempest_text::SelectionSet::caret(0));
        crate::completion::DRAIN_CARRIERS.with(|c| assert!(c.borrow()[0].ends_with("editor.rs")));
    }
    if cause == "unmark" {
        assert_eq!(selections, tempest_text::SelectionSet::caret(5));
        crate::completion::DRAIN_CARRIERS.with(|c| assert!(c.borrow()[0].ends_with("ime.rs")));
    }
    if cause == "range" {
        assert_eq!(selections, tempest_text::SelectionSet::caret(0));
    }
    if cause == "alt" {
        assert_eq!(selections.selections.len(), 2);
    }
    if cause == "undo" {
        h.redo();
        assert_eq!(h.text(), "alpha");
    } else if matches!(cause, "plain" | "paste" | "marked") {
        h.undo();
        assert_eq!(h.text(), "alpha");
    }
    h.undo();
    assert_eq!(h.text(), "a");
    assert_eq!(h.selections(), tempest_text::SelectionSet::caret(1));
    h.advance(1000);
    assert_eq!(h.accepts(), 1);
    h.shutdown();
}
#[gpui::test]
fn plain_input_runs_the_pending_accept_first(cx: &mut TestAppContext) {
    pending_carrier(cx, "plain");
}
#[gpui::test]
fn marked_text_start_runs_the_pending_accept_first(cx: &mut TestAppContext) {
    pending_carrier(cx, "marked");
}
#[gpui::test]
fn unmark_text_runs_the_pending_accept_first(cx: &mut TestAppContext) {
    pending_carrier(cx, "unmark");
}
#[gpui::test]
fn a_selected_range_callback_runs_the_pending_accept_first(cx: &mut TestAppContext) {
    pending_carrier(cx, "range");
}
#[gpui::test]
fn paste_runs_the_pending_accept_first(cx: &mut TestAppContext) {
    pending_carrier(cx, "paste");
}
#[gpui::test]
fn undo_runs_the_pending_accept_first(cx: &mut TestAppContext) {
    pending_carrier(cx, "undo");
}
#[gpui::test]
fn a_click_runs_the_pending_accept_first(cx: &mut TestAppContext) {
    pending_carrier(cx, "click");
}
#[gpui::test]
fn alt_click_runs_the_pending_accept_first(cx: &mut TestAppContext) {
    pending_carrier(cx, "alt");
}
#[gpui::test]
fn a_drag_runs_the_pending_accept_first(cx: &mut TestAppContext) {
    pending_carrier(cx, "drag");
}
#[gpui::test]
fn escape_runs_the_pending_accept_first(cx: &mut TestAppContext) {
    pending_carrier(cx, "escape");
}
#[gpui::test]
fn server_stop_runs_the_pending_accept_unresolved(cx: &mut TestAppContext) {
    pending_carrier(cx, "stop");
}
#[gpui::test]
fn restart_runs_the_pending_accept_unresolved(cx: &mut TestAppContext) {
    pending_carrier(cx, "restart");
}
#[gpui::test]
fn a_tab_switch_runs_the_pending_accept_first(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "a", true);
    let first = h.owner.read_with(&h.v, |v, _| v.documents.active.unwrap());
    let path = h.fixture.root.join("b.ts");
    std::fs::write(&path, "second").unwrap();
    h.owner.update(&mut h.v, |v, cx| v.open_document(path, cx));
    h.until(|v| {
        v.documents.active().unwrap().name() == "b.ts"
            && v.documents.active().unwrap().buffer.is_some()
    });
    let second = h.owner.read_with(&h.v, |v, _| v.documents.active.unwrap());
    h.v.update(|w, app| h.owner.update(app, |v, cx| v.switch_document(first, w, cx)));
    h.caret(1);
    h.resolve_mode("hold");
    h.open();
    h.accept();
    assert!(h.accepting());
    h.v.update(|w, app| {
        h.owner
            .update(app, |v, cx| v.switch_document(second, w, cx))
    });
    h.frame();
    h.owner.read_with(&h.v, |v, _| {
        let d = v.documents.get(first).unwrap();
        assert_eq!(d.buffer.as_ref().unwrap().serialize(), "alpha");
        assert_eq!(d.selections, tempest_text::SelectionSet::caret(5));
        assert!(d.completion.pending.is_none());
        assert_eq!(d.version, 1);
        assert_eq!(d.completion.next_accept, 1);
    });
    h.v.update(|w, app| h.owner.update(app, |v, cx| v.switch_document(first, w, cx)));
    assert_eq!(h.accepts(), 0); // Leaving-document drains have no UI duties.
    h.undo();
    assert_eq!(h.text(), "a");
    h.shutdown();
}
#[gpui::test]
fn closing_or_reloading_runs_the_pending_accept_first(cx: &mut TestAppContext) {
    for reload in [false, true] {
        let mut h = Harness::held(cx);
        h.owner.update(&mut h.v, |v, cx| {
            if reload {
                let id = v.documents.active.unwrap();
                v.dialog = Some(crate::state::dialog::Dialog::conflict(
                    id,
                    "a.ts",
                    "a.ts".into(),
                    false,
                ));
                v.respond_dialog(crate::state::dialog::Choice::Reload, cx);
            } else {
                v.close_tab_action(cx);
            }
        });
        h.frame();
        assert_eq!(h.accepts(), 1);
        assert!(!h.accepting());
        if reload {
            h.until(|v| v.documents.active().unwrap().file.is_some());
            assert_eq!(h.text(), "a");
            h.undo();
            assert_eq!(h.text(), "alpha");
        } else {
            assert_eq!(h.text(), "alpha");
            assert!(h.owner.read_with(&h.v, |v, _| v.dialog.is_some()));
            h.v.simulate_keystrokes("escape");
        }
        h.undo();
        assert_eq!(h.text(), "a");
        assert_eq!(h.selections(), tempest_text::SelectionSet::caret(1));
        h.advance(1000);
        assert_eq!(h.accepts(), 1);
        h.shutdown();
    }
}

const COMPLETION_IMPORT: &str = "import { format } from \"./format\";\n";
fn import_completion(cx: &mut TestAppContext) -> Harness {
    let mut h = Harness::new(cx, "// header\n\nfor", true);
    h.caret(h.text().len());
    h.items(serde_json::json!([{"label":"format"}]));
    h.resolve_answer(serde_json::json!({"insertText":"format(${1:value}, ${2:options})$0","insertTextFormat":2,"additionalTextEdits":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"newText":COMPLETION_IMPORT}]}));
    h.open();
    h.resolved(0);
    h
}
#[gpui::test]
fn accepting_an_unimported_export_adds_its_import_in_the_same_transaction(cx: &mut TestAppContext) {
    let mut h = import_completion(cx);
    h.accept();
    assert_eq!(
        h.text(),
        format!("{COMPLETION_IMPORT}// header\n\nformat(value, options)")
    );
    let start = h.text().find("value").unwrap();
    assert_eq!(h.selections().selections[0].range(), start..start + 5);
    assert_eq!(h.accepts(), 1);
    h.shutdown();
}
#[gpui::test]
fn undo_removes_the_text_and_the_import_together(cx: &mut TestAppContext) {
    let mut h = import_completion(cx);
    h.accept();
    h.undo();
    assert_eq!(h.text(), "// header\n\nfor");
    assert_eq!(h.selections(), tempest_text::SelectionSet::caret(14));
    h.shutdown();
}
#[gpui::test]
fn redo_restores_both(cx: &mut TestAppContext) {
    let mut h = import_completion(cx);
    h.accept();
    let accepted = h.text();
    let selected = h.selections();
    h.undo();
    h.redo();
    assert_eq!(h.text(), accepted);
    assert_eq!(h.selections(), selected);
    h.shutdown();
}
#[gpui::test]
fn an_invalid_import_set_is_dropped_whole_and_logged_once(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "// header\n\nfor", true);
    h.caret(h.text().len());
    h.items(serde_json::json!([{"label":"format"}]));
    h.resolve_answer(serde_json::json!({"insertText":"format()","additionalTextEdits":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"newText":COMPLETION_IMPORT},{"range":{"start":{"line":999,"character":0},"end":{"line":999,"character":0}},"newText":"invalid"}]}));
    h.open();
    h.resolved(0);
    h.accept();
    assert_eq!(h.text(), "// header\n\nformat()");
    assert_eq!(
        h.owner.read_with(&h.v, |v, _| v
            .documents
            .active()
            .unwrap()
            .completion
            .accept_logs),
        1
    );
    h.undo();
    assert_eq!(h.text(), "// header\n\nfor");
    h.shutdown();
}
#[gpui::test]
fn edits_after_the_answer_shift_the_import_range(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "// header\n\nfor", true);
    let end = h.text().len();
    h.owner.update(&mut h.v, |v, cx| {
        v.documents
            .active
            .and_then(|id| v.documents.get_mut(id))
            .unwrap()
            .selections = tempest_text::SelectionSet {
            selections: vec![
                tempest_text::Selection::caret(end),
                tempest_text::Selection::caret(0),
            ],
        };
        cx.notify();
    });
    h.items(serde_json::json!([{"label":"format"}]));
    h.resolve_answer(serde_json::json!({"insertText":"format()","additionalTextEdits":[{"range":{"start":{"line":1,"character":0},"end":{"line":1,"character":0}},"newText":COMPLETION_IMPORT}]}));
    h.open();
    h.resolved(0);
    h.v.update(|w, app| {
        h.owner.update(app, |v, cx| {
            v.replace_text_in_range(None, "m", w, cx);
            assert!(v.accept_completion(w, cx));
        })
    });
    h.frame();
    assert_eq!(
        h.text(),
        format!("m// header\n{COMPLETION_IMPORT}\nformat()")
    );
    assert_eq!(h.selections().selections.len(), 2);
    h.undo();
    assert_eq!(h.text(), "m// header\n\nform");
    h.shutdown();
}
#[gpui::test]
fn import_is_applied_once_with_several_carets(cx: &mut TestAppContext) {
    let text = "// header\n\nfor\nfor\nfor";
    let mut h = Harness::new(cx, text, true);
    let carets: Vec<_> = text
        .match_indices("for")
        .map(|(at, _)| tempest_text::Selection::caret(at + 3))
        .collect();
    h.owner.update(&mut h.v, |v, cx| {
        v.documents
            .active
            .and_then(|id| v.documents.get_mut(id))
            .unwrap()
            .selections = tempest_text::SelectionSet { selections: carets };
        cx.notify();
    });
    h.items(serde_json::json!([{"label":"format"}]));
    h.resolve_answer(serde_json::json!({"insertText":"format()","additionalTextEdits":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"newText":COMPLETION_IMPORT}]}));
    h.open();
    h.resolved(0);
    h.accept();
    assert_eq!(
        h.text(),
        format!("{COMPLETION_IMPORT}// header\n\nformat()\nformat()\nformat()")
    );
    assert_eq!(h.text().matches(COMPLETION_IMPORT).count(), 1);
    assert_eq!(h.selections().selections.len(), 3);
    h.undo();
    assert_eq!(h.text(), text);
    h.shutdown();
}

fn multiple_completion(
    cx: &mut TestAppContext,
    text: &str,
    carets: Vec<tempest_text::Selection>,
) -> Harness {
    let mut h = Harness::with_resolve(cx, text, true, false);
    h.owner.update(&mut h.v, |v, cx| {
        v.documents
            .active
            .and_then(|id| v.documents.get_mut(id))
            .unwrap()
            .selections = tempest_text::SelectionSet { selections: carets };
        cx.notify();
    });
    h.answer(false, &["alpha"]);
    h.open();
    h.accept();
    h
}
#[gpui::test]
fn accept_replaces_the_same_word_at_every_caret(cx: &mut TestAppContext) {
    use tempest_text::Selection;
    let mut h = multiple_completion(
        cx,
        "a\na\na",
        vec![
            Selection::caret(3),
            Selection::caret(1),
            Selection::caret(5),
        ],
    );
    assert_eq!(h.text(), "alpha\nalpha\nalpha");
    assert_eq!(
        h.selections().selections,
        vec![
            Selection::caret(11),
            Selection::caret(5),
            Selection::caret(17)
        ]
    );
    h.shutdown();
}
#[gpui::test]
fn a_caret_with_different_text_is_left_unchanged(cx: &mut TestAppContext) {
    use tempest_text::Selection;
    let mut h = multiple_completion(cx, "a\nb", vec![Selection::caret(1), Selection::caret(3)]);
    assert_eq!(h.text(), "alpha\nb");
    assert_eq!(
        h.selections().selections,
        vec![Selection::caret(5), Selection::caret(7)]
    );
    h.shutdown();
}
#[gpui::test]
fn a_non_empty_secondary_selection_is_left_unchanged(cx: &mut TestAppContext) {
    use tempest_text::Selection;
    let mut h = multiple_completion(
        cx,
        "a\na",
        vec![Selection::caret(1), Selection { anchor: 2, head: 3 }],
    );
    assert_eq!(h.text(), "alpha\na");
    assert_eq!(
        h.selections().selections,
        vec![Selection::caret(5), Selection { anchor: 6, head: 7 }]
    );
    h.shutdown();
}
#[gpui::test]
fn accept_at_a_thousand_carets_stays_within_the_cap(cx: &mut TestAppContext) {
    use tempest_text::{Selection, SelectionSet};
    let mut carets = vec![Selection::caret(1001)];
    carets.extend(
        (0..1000)
            .filter(|row| *row != 500)
            .map(|row| Selection::caret(row * 2 + 1)),
    );
    let mut h = multiple_completion(cx, &"a\n".repeat(1000), carets.clone());
    assert_eq!(h.text(), "alpha\n".repeat(1000));
    assert_eq!(h.selections().selections.len(), SelectionSet::MAX);
    assert_eq!(h.selections().selections[0], Selection::caret(3005));
    h.undo();
    assert_eq!(h.text(), "a\n".repeat(1000));
    assert_eq!(h.selections().selections, carets);
    h.shutdown();
}
#[gpui::test]
fn multi_caret_accept_is_one_undo_step(cx: &mut TestAppContext) {
    use tempest_text::Selection;
    let before = vec![
        Selection::caret(3),
        Selection::caret(1),
        Selection::caret(5),
    ];
    let mut h = multiple_completion(cx, "a\na\na", before.clone());
    h.undo();
    assert_eq!(h.text(), "a\na\na");
    assert_eq!(h.selections().selections, before);
    h.redo();
    assert_eq!(h.text(), "alpha\nalpha\nalpha");
    h.shutdown();
}
#[gpui::test]
fn no_caret_is_lost_after_accept(cx: &mut TestAppContext) {
    use tempest_text::Selection;
    let mut h = multiple_completion(
        cx,
        "a\nb\na",
        vec![
            Selection::caret(5),
            Selection::caret(1),
            Selection::caret(3),
        ],
    );
    assert_eq!(h.text(), "alpha\nb\nalpha");
    assert_eq!(
        h.selections().selections,
        vec![
            Selection::caret(13),
            Selection::caret(5),
            Selection::caret(7)
        ]
    );
    assert_eq!(h.selections().selections.len(), 3);
    h.shutdown();
}

fn key_completion(cx: &mut TestAppContext) -> Harness {
    let mut h = Harness::with_resolve(cx, "a", true, false);
    h.caret(1);
    h.open();
    h
}
#[gpui::test]
fn enter_inserts_exactly_the_completion_and_no_newline(cx: &mut TestAppContext) {
    let mut h = key_completion(cx);
    h.v.simulate_keystrokes("enter");
    assert_eq!(h.text(), "alpha");
    assert_eq!(
        h.selections().selections,
        vec![tempest_text::Selection::caret(5)]
    );
    assert_eq!(h.accepts(), 1);
    assert!(!h.shown());
    h.shutdown();
}
#[gpui::test]
fn tab_inserts_exactly_the_completion_with_no_indent_or_focus_cycling(cx: &mut TestAppContext) {
    let mut h = key_completion(cx);
    h.v.simulate_keystrokes("tab");
    assert_eq!(h.text(), "alpha");
    assert_eq!(h.accepts(), 1);
    h.v.update(|w, app| {
        h.owner.read_with(app, |v, _| {
            assert!(v.editor_focused());
            assert!(v.focus_handle.is_focused(w));
        })
    });
    h.shutdown();
}
#[gpui::test]
fn up_and_down_change_only_the_selected_row(cx: &mut TestAppContext) {
    let mut h = key_completion(cx);
    let before = h.selections();
    let version = h
        .owner
        .read_with(&h.v, |v, _| v.documents.active().unwrap().version);
    let count = h.list().unwrap().view.len();
    assert!(count > 1);
    h.v.simulate_keystrokes("up");
    assert_eq!(h.list().unwrap().selected, count - 1);
    h.v.simulate_keystrokes("down");
    assert_eq!(h.list().unwrap().selected, 0);
    h.v.simulate_keystrokes("down");
    assert_eq!(h.list().unwrap().selected, 1);
    assert_eq!(h.text(), "a");
    assert_eq!(h.selections(), before);
    assert_eq!(
        h.owner
            .read_with(&h.v, |v, _| v.documents.active().unwrap().version),
        version
    );
    assert_eq!(h.accepts(), 0);
    h.shutdown();
}
#[gpui::test]
fn page_keys_move_by_one_page(cx: &mut TestAppContext) {
    let mut h = Harness::with_resolve(cx, "a", true, false);
    h.items(serde_json::json!(
        (0..25)
            .map(|n| serde_json::json!({"label":format!("a{n:02}")}))
            .collect::<Vec<_>>()
    ));
    h.caret(1);
    h.open();
    let before = h.selections();
    let page = h.v.read(|app| {
        app.global::<ThemeAdapter>()
            .scales
            .metric
            .completion_max_rows as usize
    });
    h.v.simulate_keystrokes("pagedown");
    assert_eq!(h.list().unwrap().selected, page);
    h.v.simulate_keystrokes("pageup");
    assert_eq!(h.list().unwrap().selected, 0);
    for (row, key, expected) in [(20, "pagedown", 24), (3, "pageup", 0)] {
        h.owner.update(&mut h.v, |v, _| {
            v.documents
                .active
                .and_then(|id| v.documents.get_mut(id))
                .unwrap()
                .completion
                .showing
                .as_mut()
                .unwrap()
                .selected = row;
        });
        h.v.simulate_keystrokes(key);
        assert_eq!(h.list().unwrap().selected, expected);
        h.v.simulate_keystrokes(key);
        assert_eq!(h.list().unwrap().selected, expected);
    }
    h.v.simulate_keystrokes("up");
    assert_eq!(h.list().unwrap().selected, 24);
    h.v.simulate_keystrokes("down");
    assert_eq!(h.list().unwrap().selected, 0);
    assert_eq!(h.text(), "a");
    assert_eq!(h.selections(), before);
    h.shutdown();
}
fn key_completion_with_find(cx: &mut TestAppContext) -> Harness {
    let mut h = Harness::with_resolve(cx, "a\na\na", true, false);
    h.owner.update(&mut h.v, |v, cx| {
        v.documents
            .active
            .and_then(|id| v.documents.get_mut(id))
            .unwrap()
            .selections = tempest_text::SelectionSet {
            selections: vec![
                tempest_text::Selection::caret(3),
                tempest_text::Selection::caret(1),
                tempest_text::Selection::caret(5),
            ],
        };
        cx.notify();
    });
    h.v.update(|w, app| {
        h.owner.update(app, |v, cx| {
            v.open_find(w, cx);
            v.focus_editor(w, cx);
        })
    });
    h.open();
    h
}
#[gpui::test]
fn escape_with_three_carets_and_the_find_bar_closes_only_completion(cx: &mut TestAppContext) {
    let mut h = key_completion_with_find(cx);
    let before = h.selections();
    h.v.simulate_keystrokes("escape");
    assert!(!h.shown());
    assert!(h.owner.read_with(&h.v, |v, _| v.find_open()));
    assert_eq!(h.selections(), before);
    assert_eq!(h.text(), "a\na\na");
    assert_eq!(h.accepts(), 0);
    h.shutdown();
}
#[gpui::test]
fn a_second_escape_follows_the_existing_order(cx: &mut TestAppContext) {
    let mut h = key_completion_with_find(cx);
    let before = h.selections();
    h.v.simulate_keystrokes("escape");
    assert!(!h.shown());
    assert!(h.owner.read_with(&h.v, |v, _| v.find_open()));
    h.v.simulate_keystrokes("escape");
    assert!(h.owner.read_with(&h.v, |v, _| v.find_open()));
    assert_eq!(h.selections().selections, vec![before.selections[0]]);
    h.v.simulate_keystrokes("escape");
    assert!(!h.owner.read_with(&h.v, |v, _| v.find_open()));
    assert_eq!(h.selections().selections, vec![before.selections[0]]);
    h.shutdown();
    let mut h = key_completion(cx);
    h.signature();
    h.v.simulate_keystrokes("escape");
    assert!(!h.shown());
    assert!(
        h.owner
            .read_with(&h.v, |v, _| v.signature.showing.is_some())
    );
    h.v.simulate_keystrokes("escape");
    assert!(
        h.owner
            .read_with(&h.v, |v, _| v.signature.showing.is_none())
    );
    h.shutdown();
}
#[gpui::test]
fn shift_up_cmd_up_and_cmd_enter_keep_their_meaning(cx: &mut TestAppContext) {
    for key in ["shift-up", "cmd-up", "cmd-enter"] {
        let mut h = Harness::with_resolve(cx, "a\na\na", true, false);
        h.caret(3);
        h.open();
        h.v.simulate_keystrokes(key);
        match key {
            "shift-up" => assert_eq!(
                h.selections().selections,
                vec![tempest_text::Selection { anchor: 3, head: 1 }]
            ),
            "cmd-up" => assert_eq!(
                h.selections().selections,
                vec![tempest_text::Selection::caret(0)]
            ),
            _ => assert_eq!(h.text(), "a\na\n\na"),
        }
        assert_eq!(h.accepts(), 0);
        h.shutdown();
    }
}
#[gpui::test]
fn printable_keys_are_never_consumed(cx: &mut TestAppContext) {
    let mut h = key_completion(cx);
    h.v.simulate_keystrokes("l p");
    h.frame();
    assert_eq!(h.text(), "alp");
    assert_eq!(h.list().unwrap().query, "alp");
    assert_eq!(h.accepts(), 0);
    h.shutdown();
}
#[gpui::test]
fn a_rebound_insert_newline_moves_accept_with_it(cx: &mut TestAppContext) {
    let mut h = key_completion(cx);
    h.v.update(|_, app| {
        app.clear_key_bindings();
        crate::actions::install_keymap(
            crate::state::keymap::load(
                &Default::default(),
                Some(r#"[{"key":"cmd-j","action":"InsertNewline"},{"key":"enter","action":null}]"#),
            ),
            |_| {},
            app,
        );
    });
    h.v.simulate_keystrokes("cmd-j");
    assert_eq!(h.text(), "alpha");
    assert_eq!(h.accepts(), 1);
    h.undo();
    h.open();
    h.v.simulate_keystrokes("enter");
    assert_eq!(h.text(), "a\n");
    assert_eq!(h.accepts(), 1);
    h.shutdown();
}
#[gpui::test]
fn keys_during_a_composition_go_to_the_input_method(cx: &mut TestAppContext) {
    for key in ["enter->ế", "tab->ế"] {
        let mut h = key_completion(cx);
        let list = h.list().unwrap();
        h.compose("ế");
        h.v.simulate_keystrokes("up down escape");
        assert!(h.owner.read_with(&h.v, |v, _| v.composition().is_some()));
        assert_eq!(h.list().unwrap().view, list.view);
        assert_eq!(h.list().unwrap().selected, list.selected);
        h.v.simulate_keystrokes(key);
        h.frame();
        assert_eq!(h.text(), "aế");
        assert!(h.owner.read_with(&h.v, |v, _| v.composition().is_none()));
        assert_eq!(h.accepts(), 0);
        h.shutdown();
    }
    let mut h = key_completion(cx);
    h.v.simulate_keystrokes("enter");
    assert_eq!(h.text(), "alpha");
    assert_eq!(h.accepts(), 1);
    h.shutdown();
}
fn empty_completion(cx: &mut TestAppContext, text: &str) -> Harness {
    let mut h = Harness::with_resolve(cx, text, true, false);
    h.answer(false, &[]);
    h.caret(text.len());
    h.v.simulate_keystrokes("ctrl-space");
    h.until(|v| v.documents.active().unwrap().completion.showing.is_some());
    assert!(h.list().unwrap().payload.is_empty());
    h
}
#[gpui::test]
fn the_no_suggestions_row_never_intercepts_keys(cx: &mut TestAppContext) {
    for (text, key, expected, caret) in [
        ("a", "enter", "a\n", 2),
        ("ab\ncd", "up", "ab\ncd", 2),
        ("a", "x", "ax", 2),
        ("a", "up", "a", 1),
    ] {
        let mut h = empty_completion(cx, text);
        h.v.simulate_keystrokes(key);
        h.frame();
        assert_eq!(h.text(), expected);
        assert_eq!(
            h.selections().selections,
            vec![tempest_text::Selection::caret(caret)]
        );
        assert!(!h.shown());
        assert_eq!(h.accepts(), 0);
        h.shutdown();
    }
    let mut h = empty_completion(cx, "a");
    let indent = h.owner.read_with(&h.v, |v, _| v.settings.tab_size);
    h.v.simulate_keystrokes("tab");
    h.frame();
    assert_eq!(h.text(), format!("a{}", " ".repeat(indent as usize)));
    assert!(!h.shown());
    assert_eq!(h.accepts(), 0);
    h.shutdown();
}
#[gpui::test]
fn ctrl_space_is_bound_to_trigger_completion(cx: &mut TestAppContext) {
    use crate::state::actions::ActionId;
    let mut h = Harness::with_resolve(cx, "a", true, false);
    h.owner
        .update(&mut h.v, |v, _| v.settings.completion_auto = false);
    h.caret(1);
    let spec = ActionId::TriggerCompletion.spec();
    assert_eq!(spec.title, "Trigger Completion");
    assert!(spec.palette_listable);
    assert_eq!(spec.shortcut.unwrap().keystroke(), "ctrl-space");
    h.v.simulate_keystrokes("ctrl-space");
    h.ready();
    assert!(h.list().unwrap().manual);
    assert_eq!(h.requests(), 1);
    h.shutdown();
}
#[gpui::test]
fn trigger_completion_runs_a_pending_syntax_command_first(cx: &mut TestAppContext) {
    let mut h = Harness::with_resolve(cx, "f(a)", true, false);
    h.caret(1);
    h.pending();
    h.v.simulate_keystrokes("ctrl-space");
    h.wait_messages("textDocument/completion", 1);
    assert_eq!(h.selections().selections[0].head, 3);
    assert_eq!(
        h.fixture
            .messages()
            .iter()
            .find(|m| m["method"] == "textDocument/completion")
            .unwrap()["params"]["position"]["character"],
        3
    );
    assert!(h.owner.read_with(&h.v, |v, _| {
        v.documents
            .active()
            .unwrap()
            .syntax
            .pending_command
            .is_none()
    }));
    h.shutdown();
}
#[gpui::test]
fn trigger_completion_is_disabled_without_the_capability_read_only_large_or_marked(
    cx: &mut TestAppContext,
) {
    for mode in ["capability", "read-only", "large", "marked"] {
        let mut h = Harness::with_resolve(cx, "a", mode != "capability", false);
        h.caret(1);
        h.owner.update(&mut h.v, |v, cx| {
            let doc = v
                .documents
                .active
                .and_then(|id| v.documents.get_mut(id))
                .unwrap();
            if mode == "read-only" {
                doc.read_only_reason = Some("test read only".into());
            }
            if mode == "large" {
                doc.mode = crate::state::file_policy::FileMode::Large {
                    size_bytes: 21_000_000,
                };
            }
            cx.notify();
        });
        if mode == "marked" {
            h.compose("ế");
        }
        h.frame();
        assert!(!h.owner.read_with(&h.v, |v, _| {
            crate::state::actions::ActionId::TriggerCompletion
                .spec()
                .enabled(&v.action_context(), true)
        }));
        h.v.simulate_keystrokes("ctrl-space");
        h.frame();
        h.no_request();
        h.shutdown();
    }
}
#[gpui::test]
fn clicking_a_row_accepts_it(cx: &mut TestAppContext) {
    let mut h = key_completion(cx);
    let row = h.v.debug_bounds("completion-row-0").unwrap();
    h.v.simulate_click(row.center(), Default::default());
    h.frame();
    assert_eq!(h.text(), "alpha");
    assert_eq!(h.accepts(), 1);
    assert!(!h.shown());
    h.shutdown();
}

#[gpui::test]
fn escape_closes_signature_help_before_ending_the_snippet_session(cx: &mut TestAppContext) {
    let mut h = Harness::with_resolve(cx, "f", true, false);
    h.caret(1);
    h.items(
        serde_json::json!([{"label":"f","insertText":"f(${1:a}, ${2:b})$0","insertTextFormat":2}]),
    );
    h.open();
    h.v.simulate_keystrokes("tab");
    h.signature();
    let state = |v: &Foundation| {
        (
            v.signature.showing.is_some(),
            v.documents.active().unwrap().snippet.is_some(),
        )
    };
    assert_eq!(h.owner.read_with(&h.v, |v, _| state(v)), (true, true));
    h.v.simulate_keystrokes("escape");
    assert_eq!(h.owner.read_with(&h.v, |v, _| state(v)), (false, true));
    h.v.simulate_keystrokes("escape");
    assert_eq!(h.owner.read_with(&h.v, |v, _| state(v)), (false, false));
    h.shutdown();
}

#[gpui::test]
fn escape_closes_hover_before_ending_a_mirrored_snippet_session(cx: &mut TestAppContext) {
    use crate::state::{diagnostics::Target, hover::WordKey};
    let mut h = Harness::with_resolve(cx, "f\nf", true, false);
    h.caret(1);
    h.v.simulate_keystrokes("alt-cmd-down");
    h.items(serde_json::json!([{"label":"f","insertText":"f(${1:a})$0","insertTextFormat":2}]));
    h.open();
    h.v.simulate_keystrokes("tab");
    // Accepting replaces the diagnosed word. Wait for the diagnostic on the
    // accepted document before showing hover, which validates its target.
    h.until(|view| {
        !view
            .documents
            .active()
            .unwrap()
            .diagnostics
            .entries
            .is_empty()
    });
    h.owner.update(&mut h.v, |view, cx| {
        let doc = view.documents.active().unwrap();
        let word = WordKey {
            document: doc.id,
            version: doc.version,
            range: 0..1,
            selections: doc.selections.clone(),
        };
        let target = Target {
            document: doc.id,
            version: doc.version,
            diagnostic: doc.diagnostics.entries[0].clone(),
            related: vec![],
            bounds: Default::default(),
        };
        view.diagnostic_hover
            .show_at_caret(Some(target), Some(word), 0);
        cx.notify();
    });
    h.v.run_until_parked();
    let state = |v: &Foundation| {
        (
            v.diagnostic_hover_visible(),
            v.documents.active().unwrap().snippet.is_some(),
        )
    };
    let before = h.selections();
    assert_eq!(before.selections.len(), 2);
    assert_eq!(h.owner.read_with(&h.v, |v, _| state(v)), (true, true));
    h.v.simulate_keystrokes("escape");
    assert_eq!(h.owner.read_with(&h.v, |v, _| state(v)), (false, true));
    h.v.simulate_keystrokes("escape");
    assert_eq!(h.owner.read_with(&h.v, |v, _| state(v)), (false, false));
    assert_eq!(h.selections(), before);
    h.shutdown();
}

fn before_displaced_list_sync(cx: &mut TestAppContext) -> Harness {
    let mut h = Harness::new(cx, "a\na", true);
    h.caret(1);
    h.v.simulate_keystrokes("alt-cmd-down");
    h.resolve_mode("hold");
    h.open();
    h
}

fn type_before_displaced_list_sync(
    view: &mut Foundation,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<Foundation>,
) {
    use crate::state::completion::ResolveState;
    view.replace_text_in_range(None, "l", window, cx);
    let list = view
        .documents
        .active()
        .unwrap()
        .completion
        .showing
        .as_ref()
        .unwrap();
    assert!(list.displaced);
    let row = &list.view[list.selected];
    assert!(matches!(
        list.resolve.get(&row.item),
        None | Some(ResolveState::NotRequested)
    ));
}

#[gpui::test]
fn clicking_before_displaced_list_sync_must_not_resolve_old_context(cx: &mut TestAppContext) {
    use gpui::{MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput};
    let mut h = before_displaced_list_sync(cx);
    let position = h.v.debug_bounds("completion-row-0").unwrap().center();
    h.v.update(|window, app| {
        h.owner.update(app, |view, cx| {
            type_before_displaced_list_sync(view, window, cx)
        });
        window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position,
                click_count: 1,
                ..Default::default()
            }),
            app,
        );
        window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position,
                click_count: 1,
                ..Default::default()
            }),
            app,
        );
        assert!(
            h.owner
                .read(app)
                .documents
                .active()
                .unwrap()
                .completion
                .pending
                .is_none(),
            "displaced data must not start a resolve wait"
        );
    });
    assert_eq!(h.text(), "alpha\nalpha");
    h.shutdown();
    assert_eq!(h.count("completionItem/resolve"), 0);
}

#[gpui::test]
fn immediate_accept_uses_only_the_label_after_displacement(cx: &mut TestAppContext) {
    let mut h = before_displaced_list_sync(cx);
    h.v.update(|window, app| {
        h.owner.update(app, |view, cx| {
            type_before_displaced_list_sync(view, window, cx);
            assert!(view.accept_completion(window, cx));
            assert!(
                view.documents
                    .active()
                    .unwrap()
                    .completion
                    .pending
                    .is_none(),
                "a displaced item must use the immediate unresolved fallback"
            );
        });
    });
    assert_eq!(h.text(), "alpha\nalpha");
    h.shutdown();
    assert_eq!(h.count("completionItem/resolve"), 0);
}

#[gpui::test]
fn clicking_a_row_during_a_composition_commits_and_closes_without_accepting(
    cx: &mut TestAppContext,
) {
    let mut h = key_completion(cx);
    h.compose("ế");
    let row = h.v.debug_bounds("completion-row-0").unwrap();
    h.v.simulate_click(row.center(), Default::default());
    h.frame();
    assert_eq!(h.text(), "aế");
    assert_eq!(h.accepts(), 0);
    assert!(h.owner.read_with(&h.v, |v, _| v.composition().is_none()));
    assert!(!h.shown());
    h.shutdown();
}

#[gpui::test]
fn switching_twice_before_sync_closes_each_completion_owner(cx: &mut TestAppContext) {
    let mut h = Harness::with_resolve(cx, "a", true, false);
    let first = h.owner.read_with(&h.v, |v, _| v.documents.active.unwrap());
    let mut ids = Vec::new();
    for name in ["second.ts", "third.ts"] {
        let path = h.fixture.root.join(name);
        std::fs::write(&path, "").unwrap();
        h.owner
            .update(&mut h.v, |v, cx| v.open_document(path.clone(), cx));
        h.until(|v| {
            v.documents
                .active()
                .is_some_and(|d| d.name() == name && d.buffer.is_some())
        });
        ids.push(h.owner.read_with(&h.v, |v, _| v.documents.active.unwrap()));
    }
    h.v.update(|w, app| h.owner.update(app, |v, cx| v.switch_document(first, w, cx)));
    h.frame();
    h.open();
    let before = completion::CLOSE_CALLS.with(|count| count.get());
    let (remains, after_switch, after_sync) = h.v.update(|w, app| {
        h.owner.update(app, |v, cx| {
            v.switch_document(ids[0], w, cx);
            v.replace_text_in_range(None, "a", w, cx);
            assert!(v.documents.get(ids[0]).unwrap().completion.note.is_some());
            v.switch_document(ids[1], w, cx);
            let remains = v.documents.get(ids[0]).unwrap().completion.has_state();
            let after_switch = completion::CLOSE_CALLS.with(|count| count.get());
            v.sync_completion(w, cx);
            (
                remains || v.documents.get(ids[0]).unwrap().completion.has_state(),
                after_switch,
                completion::CLOSE_CALLS.with(|count| count.get()),
            )
        })
    });
    h.shutdown();
    eprintln!(
        "intermediate state={remains}, transition closes={}, sync closes={}",
        after_switch - before,
        after_sync - after_switch
    );
    assert!(
        !remains,
        "leaving an intermediate tab must close its completion state"
    );
    assert_eq!(
        after_switch,
        before + 2,
        "each owner closes at its transition"
    );
    assert_eq!(
        after_sync, after_switch,
        "sync must not close an owner twice"
    );
}

impl Harness {
    fn held_request(cx: &mut TestAppContext, text: &str) -> Self {
        let mut h = Self::new(cx, text, true);
        h.caret(text.len());
        h.mode("hold");
        h.owner
            .update(&mut h.v, |v, cx| assert!(v.trigger_completion(cx)));
        h.wait_messages("textDocument/completion", 1);
        h.frame();
        assert!(h.owner.read_with(&h.v, |v, _| {
            v.documents
                .active()
                .unwrap()
                .completion
                .requesting
                .is_some()
        }));
        h
    }
    fn release_request(&self) {
        std::fs::write(self.fixture.log.with_extension("jsonl.release"), "").unwrap();
    }
    fn no_completion_state(&self) -> bool {
        self.owner.read_with(&self.v, |v, _| {
            v.documents.tabs.iter().all(|d| {
                d.completion.showing.is_none()
                    && d.completion.requesting.is_none()
                    && d.completion.pending.is_none()
            })
        })
    }
    fn stop_server(&mut self) {
        self.owner.update(&mut self.v, |v, cx| {
            v.receive_language_event(
                v.lsp_epoch,
                crate::state::lsp::Event::State {
                    server: tempest_lsp::lifecycle::ServerId(1),
                    state: tempest_lsp::lifecycle::State::Stopped("in flight".into()),
                    connection: None,
                },
                cx,
            )
        });
    }
}

fn wait_for_completion_server_restart(h: &Harness, first_process: u32) {
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    loop {
        h.v.run_until_parked();
        let process = h.owner.read_with(&h.v, |v, _| {
            v.lsp_status
                .connection
                .as_ref()
                .filter(|connection| connection.generation == 2)
                .map(|connection| connection.process_id)
        });
        if let Some(process) = process {
            assert_ne!(process, first_process);
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "server exit did not clear the old generation and start generation 2"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[gpui::test]
fn a_real_server_exit_during_a_completion_request_clears_completion_and_serves_a_fresh_request(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::with_resolve(cx, "a", true, false);
    h.caret(1);
    h.answer(true, &["alpha"]);
    h.open();
    let first_process = h.owner.read_with(&h.v, |v, _| {
        let connection = v.lsp_status.connection.as_ref().unwrap();
        assert_eq!(connection.generation, 1);
        connection.process_id
    });
    let cleared = std::rc::Rc::new(std::cell::Cell::new(None));
    let starting = cleared.clone();
    let _observer = h.v.update(|_, app| {
        app.observe(&h.owner, move |owner, app| {
            let view = owner.read(app);
            if matches!(
                view.lsp_status.state,
                Some(tempest_lsp::lifecycle::State::Starting)
            ) && starting.get().is_none()
            {
                // Notifications are delivered before the test-mode dirty-window draw.
                starting.set(Some(
                    view.documents
                        .tabs
                        .iter()
                        .all(|doc| !doc.completion.has_state()),
                ));
            }
        })
    });
    h.mode("hold");
    h.fixture.exit_on("textDocument/completion", 1);
    // An incomplete list stays visible during its re-request and after a reply error.
    h.v.simulate_input("l");

    wait_for_completion_server_restart(&h, first_process);
    assert_eq!(
        cleared.get(),
        Some(true),
        "server exit must clear old completion state before a frame"
    );
    assert_eq!(h.text(), "al");
    assert_eq!(h.requests(), 2);

    h.mode("normal");
    h.answer(false, &["alpine"]);
    h.open();
    assert_eq!(h.list().unwrap().payload[0].label, "alpine");
    assert_eq!(h.requests(), 3);
    assert_eq!(h.text(), "al");
    h.shutdown();
}

#[gpui::test]
fn a_real_server_exit_during_the_accept_resolve_applies_one_unresolved_edit(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, "a", true);
    h.caret(1);
    h.resolve_mode("hold");
    h.resolve_answer(serde_json::json!({"insertText":"resolved replacement"}));
    h.open();
    assert!(
        matches!(
            h.resolve_state(0),
            None | Some(completion::ResolveState::NotRequested)
        ),
        "accept must start the resolve"
    );
    h.fixture.exit_on("completionItem/resolve", 1);
    let first_process = h.v.update(|window, app| {
        h.owner.update(app, |v, cx| {
            let connection = v.lsp_status.connection.as_ref().unwrap();
            assert_eq!(connection.generation, 1);
            let process = connection.process_id;
            assert!(v.accept_completion(window, cx));
            assert!(v.documents.active().unwrap().completion.pending.is_some());
            process
        })
    });

    wait_for_completion_server_restart(&h, first_process);
    assert_eq!(h.resolves(), 1);
    assert!(!h.accepting(), "server exit must drain the pending accept");
    assert_eq!(h.text(), "alpha");
    assert_eq!(h.accepts(), 1);
    assert_eq!(
        h.owner
            .read_with(&h.v, |v, _| v.completion_ui.unresolved_accepts),
        1
    );
    h.undo();
    assert_eq!(h.text(), "a");

    h.answer(false, &["azure"]);
    h.resolve_mode("normal");
    h.open();
    assert_eq!(h.list().unwrap().payload[0].label, "azure");
    h.advance(1_000);
    assert_eq!(h.accepts(), 1);
    assert_eq!(h.text(), "a");
    h.shutdown();
}

#[gpui::test]
fn closing_the_tab_during_an_in_flight_completion_drops_its_answer(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "a", true);
    let first = h.owner.read_with(&h.v, |v, _| v.documents.active.unwrap());
    let other = h.fixture.root.join("b.ts");
    std::fs::write(&other, "b").unwrap();
    h.owner.update(&mut h.v, |v, cx| v.open_document(other, cx));
    h.until(|v| {
        v.documents
            .active()
            .is_some_and(|d| d.name() == "b.ts" && d.buffer.is_some())
    });
    h.v.update(|w, app| h.owner.update(app, |v, cx| v.switch_document(first, w, cx)));
    h.caret(1);
    h.mode("hold");
    h.owner
        .update(&mut h.v, |v, cx| assert!(v.trigger_completion(cx)));
    h.wait_messages("textDocument/completion", 1);
    h.owner.update(&mut h.v, |v, cx| v.close_tab_action(cx));
    h.frame();
    assert!(h.owner.read_with(&h.v, |v, _| v.dialog.is_none()
        && v.documents.get(first).is_none()
        && v.documents.active().unwrap().name() == "b.ts"));
    h.mode("normal");
    h.release_request();
    h.advance(1000);
    assert!(h.no_completion_state());
    assert_eq!(h.text(), "b");
    h.caret(1);
    h.open();
    assert_eq!(h.requests(), 2, "the session is not stuck after the close");
    h.shutdown();
}
#[gpui::test]
fn a_server_stop_or_restart_during_an_in_flight_completion_leaves_no_request(
    cx: &mut TestAppContext,
) {
    for restart in [false, true] {
        let mut h = Harness::held_request(cx, "a");
        if restart {
            h.owner
                .update(&mut h.v, |v, cx| assert!(v.restart_language_server(cx)));
        } else {
            h.stop_server();
        }
        h.frame();
        assert!(h.no_completion_state(), "restart={restart}");
        h.mode("normal");
        h.release_request();
        h.advance(1000);
        assert!(h.no_completion_state(), "restart={restart}");
        assert_eq!(h.text(), "a");
        if restart {
            h.until(|v| v.language_server_ready());
            let before = h.requests();
            h.open();
            assert_eq!(
                h.requests(),
                before + 1,
                "a fresh request after the restart"
            );
        }
        h.shutdown();
    }
}
#[gpui::test]
fn a_server_stop_or_tab_close_during_an_eager_resolve_changes_no_text(cx: &mut TestAppContext) {
    for close in [false, true] {
        let mut h = Harness::new(cx, "a", true);
        h.caret(1);
        h.resolve_mode("hold");
        h.open();
        h.wait_messages("completionItem/resolve", 1);
        assert!(matches!(
            h.resolve_state(0),
            Some(completion::ResolveState::InFlight { .. })
        ));
        if close {
            let other = h.fixture.root.join("b.ts");
            std::fs::write(&other, "b").unwrap();
            let first = h.owner.read_with(&h.v, |v, _| v.documents.active.unwrap());
            h.owner.update(&mut h.v, |v, cx| v.open_document(other, cx));
            h.until(|v| {
                v.documents
                    .active()
                    .is_some_and(|d| d.name() == "b.ts" && d.buffer.is_some())
            });
            h.owner.update(&mut h.v, |v, cx| {
                v.close_document(first, cx);
                assert!(v.documents.get(first).is_none());
            });
        } else {
            h.stop_server();
        }
        h.frame();
        assert!(h.no_completion_state(), "close={close}");
        h.release();
        h.advance(1000);
        assert!(h.no_completion_state(), "close={close}");
        assert_eq!(h.text(), if close { "b" } else { "a" });
        assert_eq!(h.accepts(), 0);
        h.shutdown();
    }
}
#[gpui::test]
fn a_document_that_becomes_read_only_or_large_closes_the_popup_before_any_key(
    cx: &mut TestAppContext,
) {
    for large in [false, true] {
        let mut h = key_completion(cx);
        h.owner.update(&mut h.v, |v, _| {
            let doc = v.documents.get_mut(v.documents.active.unwrap()).unwrap();
            if large {
                doc.mode = crate::state::file_policy::FileMode::Large {
                    size_bytes: 21_000_000,
                };
            } else {
                doc.read_only_reason = Some("became read only".into());
            }
        });
        h.frame();
        assert!(!h.shown(), "large={large}");
        h.v.simulate_keystrokes("enter");
        h.frame();
        assert_eq!(h.text(), if large { "a\n" } else { "a" }, "large={large}");
        assert_eq!(h.accepts(), 0, "large={large}");
        assert!(!h.accepting(), "large={large}");
        h.shutdown();
    }
}
#[gpui::test]
fn a_snippet_accept_with_a_skipped_caret_keeps_that_caret_and_its_text(cx: &mut TestAppContext) {
    use tempest_text::Selection;
    let mut h = Harness::with_resolve(cx, "ab\ncd\nab", true, false);
    h.owner.update(&mut h.v, |v, cx| {
        v.documents
            .get_mut(v.documents.active.unwrap())
            .unwrap()
            .selections = tempest_text::SelectionSet {
            selections: vec![
                Selection::caret(2),
                Selection::caret(5),
                Selection::caret(8),
            ],
        };
        cx.notify();
    });
    h.items(serde_json::json!([{"label":"abc","insertText":"abc(${1:x})$0","insertTextFormat":2}]));
    h.open();
    h.accept();
    assert_eq!(h.text(), "abc(x)\ncd\nabc(x)");
    let mut carets: Vec<_> = h
        .selections()
        .selections
        .iter()
        .map(|s| s.range())
        .collect();
    carets.sort_by_key(|r| r.start);
    assert!(carets.contains(&(9..9)), "the skipped caret stays after cd");
    assert!(carets.contains(&(6..6)) && carets.contains(&(16..16)));
    h.shutdown();
}

/// The nesting invariant on every input path that applies an accept: a click
/// on a row, Tab, Enter, the resolve reply, the resolve timeout, the flush
/// carrier, a bound Tab and an unbound key-down. Imports are real
/// `additionalTextEdits` from the fake server's resolve reply.
#[cfg(test)]
mod nesting_invariant_paths {
    use super::*;
    use std::ops::Range;

    const IMPORT: &str = "import { xval } from './x';\n";

    struct Row {
        name: &'static str,
        outer: &'static str,
        typed: &'static str,
        label: &'static str,
        inner: &'static str,
        snippet: bool,
        /// The line of the import in the text before the accept.
        import: Option<u32>,
        /// The text of the next stop after the accept: the outer's or the inner's.
        next: &'static str,
        inner_session: bool,
    }

    fn doc_order(s: &tempest_text::SelectionSet) -> Vec<Range<usize>> {
        let mut r: Vec<_> = s.selections.iter().map(|s| s.range()).collect();
        r.sort_by_key(|r| (r.start, r.end));
        r
    }

    type Session = (Vec<Vec<Range<usize>>>, usize, bool);

    fn session(h: &Harness) -> Option<Session> {
        h.owner.read_with(&h.v, |v, _| {
            let d = v.documents.active().unwrap();
            d.snippet
                .as_ref()
                .map(|s| (s.stops.clone(), s.current, s.mirror_complete(&d.selections)))
        })
    }

    fn selected_text(h: &Harness) -> String {
        let text = h.text();
        let primary = h.selections().selections[0].range();
        text[primary].to_string()
    }

    fn run(cx: &mut TestAppContext, row: &Row, path: &str) -> Result<String, String> {
        let mut h = Harness::new(cx, "\nf\n", true);
        h.caret(2);
        h.items(serde_json::json!([{"label":"f","insertText":row.outer,"insertTextFormat":2}]));
        h.open();
        h.resolved(0);
        h.v.simulate_keystrokes("tab");
        h.frame();
        if session(&h).is_none() {
            h.shutdown();
            return Err("the outer session did not start".into());
        }
        if !row.typed.is_empty() {
            h.v.simulate_keystrokes(row.typed);
            h.frame();
        }
        let before = h.selections().selections.len();
        let (before_stops, before_cur, complete) =
            session(&h).expect("outer alive before the accept");
        assert!(complete, "{}: prep broke mirrors", row.name);
        let mut item =
            serde_json::json!({"label":row.label,"filterText":row.label,"insertText":row.inner});
        if row.snippet {
            item["insertTextFormat"] = serde_json::json!(2);
        }
        h.items(serde_json::json!([item]));
        let mut resolve = serde_json::json!({});
        if let Some(line) = row.import {
            resolve["additionalTextEdits"] = serde_json::json!([{
                "range":{"start":{"line":line,"character":0},"end":{"line":line,"character":0}},
                "newText":IMPORT
            }]);
        }
        h.resolve_answer(resolve);
        let resolves = h.resolves();
        h.resolve_mode(match path {
            "reply" | "flush" | "keytab" | "keydown" => "hold",
            "timeout" => "timeout",
            _ => "normal",
        });
        h.open();
        match path {
            "click" => {
                h.resolved(0);
                let bounds = h.v.debug_bounds("completion-row-0").unwrap();
                h.v.simulate_click(bounds.center(), Default::default());
                h.frame();
            }
            "tab" | "enter" => {
                h.resolved(0);
                h.v.simulate_keystrokes(path);
                h.frame();
            }
            _ => {
                h.wait_messages("completionItem/resolve", resolves + 1);
                h.v.simulate_keystrokes("tab");
                h.frame();
                if !h.accepting() {
                    h.shutdown();
                    return Err("the accept did not wait for its resolve".into());
                }
                match path {
                    "reply" => h.release(),
                    "timeout" => h.advance(5000),
                    "flush" => h
                        .owner
                        .update(&mut h.v, |v, cx| v.flush_pending_command(cx)),
                    "keytab" => h.v.simulate_keystrokes("tab"),
                    "keydown" => {
                        use crate::completion::DRAIN_CARRIERS;
                        DRAIN_CARRIERS.with(|c| c.borrow_mut().clear());
                        h.v.simulate_keystrokes("f24");
                        let first = DRAIN_CARRIERS.with(|c| c.borrow().first().copied());
                        if !first.is_some_and(|file| file.ends_with("/foundation.rs")) {
                            h.shutdown();
                            return Err(format!(
                                "expected F24 to drain from foundation.rs, first carrier: {first:?}"
                            ));
                        }
                    }
                    _ => unreachable!(),
                }
                h.until(|v| v.documents.active().unwrap().completion.pending.is_none());
                h.frame();
            }
        }
        let text = h.text();
        let after = h.selections();
        let s = session(&h);
        let observed = format!(
            "text={text:?} after={:?} session={:?}",
            doc_order(&after),
            s.as_ref().map(|(st, c, mc)| (st.len(), *c, *mc))
        );
        let mut errors = Vec::new();
        let resolved = matches!(path, "click" | "tab" | "enter" | "reply");
        if row.import.is_some() && resolved != text.contains(IMPORT) {
            errors.push(format!(
                "import applied: {}, expected {resolved}",
                text.contains(IMPORT)
            ));
        }
        match &s {
            None => errors.push("no session after the accept".into()),
            Some((_, _, false)) => errors.push("session is not mirror-complete".into()),
            Some((stops, current, _)) if path == "keytab" => {
                // The key that drained the accept then moved to the next stop.
                let mut next = stops[*current].clone();
                next.sort_by_key(|r| (r.start, r.end));
                if *current != before_cur + 1
                    || doc_order(&after) != next
                    || selected_text(&h) != row.next
                {
                    errors.push(format!(
                        "the draining Tab did not reach the next stop {:?} (current {current})",
                        row.next
                    ));
                }
            }
            Some((stops, current, _)) => {
                let expected_current = if row.inner_session { 0 } else { before_cur };
                if *current != expected_current
                    || (!row.inner_session
                        && (stops.len() != before_stops.len() || after.selections.len() != before))
                {
                    errors.push(format!(
                        "expected the {} session, got {} stops at {current} with {} selections",
                        if row.inner_session { "inner" } else { "outer" },
                        stops.len(),
                        after.selections.len()
                    ));
                }
                let next = stops.get(current + 1).cloned();
                h.v.simulate_keystrokes("tab");
                h.frame();
                let mut next = next.unwrap_or_default();
                next.sort_by_key(|r| (r.start, r.end));
                if doc_order(&h.selections()) != next || selected_text(&h) != row.next {
                    errors.push(format!(
                        "Tab selected {:?} ({:?}), expected the next stop {:?}",
                        doc_order(&h.selections()),
                        selected_text(&h),
                        row.next
                    ));
                }
            }
        }
        h.shutdown();
        if errors.is_empty() {
            Ok(observed)
        } else {
            Err(format!("{} | {observed}", errors.join("; ")))
        }
    }

    fn rows() -> Vec<Row> {
        let o2 = "f(${1:a}, $1, ${2:b})$0";
        let o3 = "f(${1:a}, ${2:b}); g($1)$0";
        let ow = "f${1:a}, ${2:b}$0";
        let r = |name, outer, typed, inner, import, next, inner_session| Row {
            name,
            outer,
            typed,
            label: "xval",
            inner,
            snippet: true,
            import,
            next,
            inner_session,
        };
        vec![
            r(
                "P1 no import, $0 after a call",
                o2,
                "x",
                "xval()$0",
                None,
                "b",
                false,
            ),
            r(
                "P2 no import, repeated $0",
                o2,
                "x",
                "xval($0, $0)",
                None,
                "b",
                false,
            ),
            r(
                "P3 no import, new session",
                o2,
                "x",
                "xval(${1:v}, $1, ${2:w})$0",
                None,
                "w",
                true,
            ),
            r(
                "P4 no import, skipped non-empty",
                o3,
                "",
                "xval(${1:value}, $1)$0",
                None,
                "b",
                false,
            ),
            r(
                "P5 import above, $0-only",
                o2,
                "x",
                "xval($0)",
                Some(0),
                "b",
                false,
            ),
            r(
                "P6 import below, $0-only",
                o2,
                "x",
                "xval($0)",
                Some(2),
                "b",
                false,
            ),
            r(
                "P7 import above, new session",
                o2,
                "x",
                "xval(${1:v}, ${2:w})$0",
                Some(0),
                "w",
                true,
            ),
            r(
                "P8 import above, skipped non-empty",
                o3,
                "",
                "xval(${1:value}, $1)$0",
                Some(0),
                "b",
                false,
            ),
            Row {
                name: "P9 import below, plain item",
                snippet: false,
                ..r("", o2, "x", "xval", Some(2), "b", false)
            },
            Row {
                name: "P10 word starts left of the mirror",
                label: "fxval",
                snippet: false,
                ..r("", ow, "x", "fxval", None, "b", false)
            },
        ]
    }

    #[gpui::test]
    fn every_accept_path_keeps_the_nesting_invariant(cx: &mut TestAppContext) {
        let mut failures = Vec::new();
        for path in [
            "click", "tab", "enter", "reply", "timeout", "flush", "keytab", "keydown",
        ] {
            for row in rows() {
                match run(cx, &row, path) {
                    Ok(observed) => eprintln!("PATH PASS | {path} | {} | {observed}", row.name),
                    Err(error) => {
                        eprintln!("PATH FAIL | {path} | {} | {error}", row.name);
                        failures.push(format!("{path}: {}", row.name));
                    }
                }
            }
        }
        assert!(
            failures.is_empty(),
            "{} rows break the nesting invariant: {failures:#?}",
            failures.len()
        );
    }
}
#[gpui::test]
fn trigger_completion_is_disabled_after_dont_trust_with_a_connected_server(
    cx: &mut TestAppContext,
) {
    // Mirrors the native perf driver: Don't Trust leaves the verified external
    // server connected, then the seed is typed and the action is dispatched.
    let mut h = Harness::new(cx, "", true);
    let (root, store) = (
        h.fixture.root.canonicalize().unwrap(),
        h.fixture.temp.path().join("untrusted-store"),
    );
    let trusted_available =
        h.v.update(|window, cx| window.is_action_available(&crate::actions::TriggerCompletion, cx));
    assert!(trusted_available, "control: enabled in a trusted folder");
    h.owner.update(&mut h.v, |v, _| {
        let mut trust = crate::state::trust::FolderTrust::load(root, store);
        trust.dont_trust();
        v.folder_trust = Some(trust);
        assert_eq!(v.server_trust(), Some(false));
        assert!(v.language_server_ready());
    });
    h.v.simulate_input("a");
    h.advance(1000);
    h.v.update(|w, app| w.simulate_next_frame(app));
    h.v.run_until_parked();
    let available =
        h.v.update(|window, cx| window.is_action_available(&crate::actions::TriggerCompletion, cx));
    h.v.update(|window, cx| {
        window.dispatch_action(Box::new(crate::actions::TriggerCompletion), cx)
    });
    h.advance(1000);
    let requests = h.requests();
    h.shutdown();
    assert_eq!(
        requests, 0,
        "an untrusted folder sends no completion request"
    );
    assert!(
        !available,
        "TriggerCompletion is enabled although completion refuses the untrusted folder"
    );
}

const JSON_KEY: &str = r#"{"$schema":"schema.json", "mo|": "fast"}"#;

fn json_items(owner: &Entity<Foundation>, visual: &VisualTestContext) -> Vec<String> {
    owner.read_with(visual, |view, _| {
        view.documents
            .active()
            .unwrap()
            .completion
            .showing
            .iter()
            .flat_map(|list| {
                list.view
                    .iter()
                    .map(|row| list.payload[row.item as usize].label.clone())
            })
            .collect()
    })
}

#[gpui::test]
fn json_keys_complete_without_a_language_server(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = crate::json_tests::schema_editor(
        cx,
        "tsconfig.app.json",
        r#"{"compilerOptions": {"str|": true}}"#,
    );
    visual.update(|window, cx| {
        assert!(window.is_action_available(&crate::actions::TriggerCompletion, cx));
        assert!(window.is_action_available(&crate::actions::ShowHover, cx));
        assert!(!window.is_action_available(&crate::actions::SignatureHelp, cx));
    });
    visual.simulate_keystrokes("ctrl-space");
    assert!(crate::json_tests::wait_for_json_ui(&mut visual, |visual| {
        visual.debug_bounds("completion-popup").is_some()
    }));
    assert!(
        json_items(&owner, &visual)
            .iter()
            .any(|label| label == "strict")
    );
    assert!(visual.debug_bounds("completion-popup").is_some());
}

#[gpui::test]
fn json_enum_and_boolean_values_complete_after_a_colon(cx: &mut TestAppContext) {
    for (property, expected) in [
        ("mode", vec!["\"fast\"", "\"safe\""]),
        ("enabled", vec!["false", "true"]),
    ] {
        let source = format!(r#"{{"$schema":"schema.json", "{property}"| }}"#);
        let (_temp, owner, mut visual) =
            crate::json_tests::schema_editor(cx, "config.json", &source);
        visual.simulate_input(":");
        visual.run_until_parked();
        let mut items = json_items(&owner, &visual);
        items.sort_unstable();
        assert_eq!(items, expected, "{property}");
    }
}

#[gpui::test]
fn json_completion_documentation_prefers_the_markdown_description(cx: &mut TestAppContext) {
    use tempest_lsp::hover::{Markup, MarkupKind};

    let (_temp, owner, mut visual) = crate::json_tests::schema_editor(cx, "config.json", JSON_KEY);
    owner.update(&mut visual, |view, cx| assert!(view.trigger_completion(cx)));
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        let list = view
            .documents
            .active()
            .unwrap()
            .completion
            .showing
            .as_ref()
            .unwrap();
        let item = list
            .payload
            .iter()
            .find(|item| item.label == "mode")
            .unwrap();
        assert_eq!(
            item.documentation,
            Some(Markup {
                kind: MarkupKind::Markdown,
                text: "Select **execution mode**.".into(),
            })
        );
        assert!(item.deprecated);
        let enabled = list
            .payload
            .iter()
            .find(|item| item.label == "enabled")
            .unwrap();
        assert_eq!(
            enabled.documentation,
            Some(Markup {
                kind: MarkupKind::PlainText,
                text: "Enable the feature.".into(),
            })
        );
    });
    assert!(crate::json_tests::wait_for_json_ui(&mut visual, |visual| {
        visual.debug_bounds("completion-documentation").is_some()
    }));
}

#[gpui::test]
fn json_trigger_characters_are_quote_colon_and_space_after_colon(cx: &mut TestAppContext) {
    for (source, typed, expected) in [
        (r#"{"$schema":"schema.json", |}"#, "\"", true),
        (r#"{"$schema":"schema.json", "enabled"|}"#, ":", true),
        (r#"{"$schema":"schema.json", "enabled":|}"#, " ", true),
        (r#"{"$schema":"schema.json", |}"#, " ", false),
    ] {
        let (_temp, owner, mut visual) =
            crate::json_tests::schema_editor(cx, "config.json", source);
        visual.simulate_input(typed);
        visual.run_until_parked();
        assert_eq!(
            !json_items(&owner, &visual).is_empty(),
            expected,
            "{source} + {typed:?}"
        );
    }
}

#[gpui::test]
fn accepting_a_json_key_replaces_the_core_range(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = crate::json_tests::schema_editor(
        cx,
        "config.json",
        r#"{"$schema":"schema.json", "mo|deWrong": "fast"}"#,
    );
    owner.update(&mut visual, |view, cx| assert!(view.trigger_completion(cx)));
    visual.run_until_parked();
    assert_eq!(json_items(&owner, &visual), ["mode"]);
    visual.simulate_keystrokes("enter");
    assert_eq!(
        crate::input::tests::state(&owner, &visual).0,
        r#"{"$schema":"schema.json", "mode": "fast"}"#
    );
}

#[gpui::test]
fn a_stale_json_completion_answer_is_dropped(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = crate::json_tests::schema_editor(cx, "config.json", JSON_KEY);
    owner.update_in(&mut visual, |view, window, cx| {
        view.settings.completion_auto = false;
        assert!(view.trigger_completion(cx));
        let doc = view.documents.active().unwrap();
        assert!(doc.completion.requesting.is_some());
        let old_version = doc.version;
        let caret = doc.selections.selections[0].head;
        view.replace_text_in_range(None, "d", window, cx);
        assert!(view.documents.active().unwrap().version > old_version);
        view.select_at(caret, false, false, cx);
    });
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        let completion = &view.documents.active().unwrap().completion;
        assert!(completion.requesting.is_none());
        assert!(completion.showing.is_none());
    });
}

#[gpui::test]
fn json_completion_does_not_open_while_composing(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = crate::json_tests::schema_editor(
        cx,
        "config.json",
        r#"{"$schema":"schema.json", "|": "fast"}"#,
    );
    owner.update_in(&mut visual, |view, window, cx| {
        view.replace_and_mark_text_in_range(None, "mo", None, window, cx);
        assert!(!view.trigger_completion(cx));
    });
    crate::json_tests::settle(&mut visual);
    assert!(json_items(&owner, &visual).is_empty());
    let delay = owner.update_in(&mut visual, |view, window, cx| {
        view.replace_text_in_range(None, "mo", window, cx);
        view.settings.completion_delay
    });
    visual.run_until_parked();
    visual
        .executor()
        .advance_clock(Duration::from_millis(delay.into()));
    visual.run_until_parked();
    assert_eq!(json_items(&owner, &visual), ["mode"]);
}

#[gpui::test]
fn a_json_file_without_a_schema_offers_nothing(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = crate::json_tests::schema_editor(cx, "config.json", "{|}");
    owner.update(&mut visual, |view, cx| {
        assert!(!view.trigger_completion(cx))
    });
    visual.simulate_input("\"");
    visual.run_until_parked();
    assert!(visual.debug_bounds("completion-popup").is_none());

    let (_temp, owner, mut visual) = crate::json_tests::schema_editor(cx, "config.json", JSON_KEY);
    owner.update(&mut visual, |view, cx| assert!(view.trigger_completion(cx)));
    visual.run_until_parked();
    assert_eq!(json_items(&owner, &visual), ["mode"]);
}

#[gpui::test]
fn complete_statement_accepts_the_selected_item(cx: &mut TestAppContext) {
    let source = "start();\na";
    let mut h = Harness::with_resolve(cx, source, true, false);
    h.caret(source.len());
    h.open();
    h.v.simulate_keystrokes("down shift-cmd-enter");
    h.v.run_until_parked();
    assert_eq!(h.accepts(), 1);
    let expected = "start();\nalpine;\n";
    assert_eq!(h.text(), expected);
    assert_eq!(
        h.selections(),
        tempest_text::SelectionSet::caret(expected.len())
    );
    h.shutdown();
}

#[gpui::test]
fn complete_statement_applies_the_deferred_resolve_edit_before_finishing(cx: &mut TestAppContext) {
    let source = "// imports\na";
    let mut h = Harness::new(cx, source, true);
    h.caret(source.len());
    h.resolve_mode("hold");
    h.resolve_answer(additional_at(0, "import { alpha } from './lib';\n"));
    h.open();
    h.v.simulate_keystrokes("shift-cmd-enter");
    assert!(h.accepting());
    assert_eq!(h.text(), source);
    h.release();
    h.until(|v| {
        let doc = v.documents.active().unwrap();
        doc.completion.pending.is_none() && doc.syntax.pending_command.is_none()
    });
    assert_eq!(
        h.text(),
        "import { alpha } from './lib';\n// imports\nalpha;\n"
    );
    assert_eq!(h.accepts(), 1);
    h.shutdown();
}

#[gpui::test]
fn complete_statement_after_accept_has_one_undo_step(cx: &mut TestAppContext) {
    let source = "start();\na";
    let mut h = Harness::with_resolve(cx, source, true, false);
    h.caret(source.len());
    h.open();
    h.v.simulate_keystrokes("shift-cmd-enter");
    h.v.run_until_parked();
    assert_eq!(h.text(), "start();\nalpha;\n");
    h.undo();
    assert_eq!(h.text(), source);
    assert_eq!(
        h.selections(),
        tempest_text::SelectionSet::caret(source.len())
    );
    h.redo();
    let expected = "start();\nalpha;\n";
    assert_eq!(h.text(), expected);
    assert_eq!(
        h.selections(),
        tempest_text::SelectionSet::caret(expected.len())
    );
    h.shutdown();
}

#[gpui::test]
fn complete_statement_ends_the_snippet_started_by_accept(cx: &mut TestAppContext) {
    let source = "start();\nf";
    let mut h = Harness::with_resolve(cx, source, true, false);
    h.caret(source.len());
    h.items(
        serde_json::json!([{"label":"f","insertText":"f(${1:a}, ${2:b})$0","insertTextFormat":2}]),
    );
    h.open();
    h.v.simulate_keystrokes("shift-cmd-enter");
    h.v.run_until_parked();
    let expected = "start();\nf(a, b);\n";
    assert_eq!(h.text(), expected);
    assert_eq!(
        h.selections(),
        tempest_text::SelectionSet::caret(expected.len())
    );
    h.owner.read_with(&h.v, |v, _| {
        assert!(v.documents.active().unwrap().snippet.is_none());
    });
    h.shutdown();
}

#[gpui::test]
fn complete_statement_does_not_carry_a_refused_accept_into_plain_enter(cx: &mut TestAppContext) {
    let mut h = Harness::with_resolve(cx, "a", true, false);
    h.caret(1);
    h.open();
    h.v.update(|window, app| {
        h.owner.update(app, |view, cx| {
            use crate::state::actions::ActionId;

            let document = view.documents.active.unwrap();
            let selected = &mut view
                .documents
                .get_mut(document)
                .unwrap()
                .completion
                .showing
                .as_mut()
                .unwrap()
                .selected;
            let previous = std::mem::replace(selected, usize::MAX);
            view.editor_command(ActionId::CompleteStatement, window, cx);
            view.documents
                .get_mut(document)
                .unwrap()
                .completion
                .showing
                .as_mut()
                .unwrap()
                .selected = previous;
        });
    });
    assert_eq!(h.text(), "a");
    assert_eq!(h.accepts(), 0);
    h.v.simulate_keystrokes("enter");
    h.v.run_until_parked();
    assert_eq!(h.text(), "alpha");
    assert_eq!(h.accepts(), 1);
    h.shutdown();
}

#[gpui::test]
fn complete_statement_runs_when_typing_drains_a_held_accept(cx: &mut TestAppContext) {
    let source = "start();\na";
    let mut h = Harness::new(cx, source, true);
    h.caret(source.len());
    h.resolve_mode("hold");
    h.open();
    h.v.simulate_keystrokes("shift-cmd-enter");
    assert!(h.accepting());
    h.v.simulate_keystrokes("x");
    h.release();
    h.advance(1000);
    assert!(!h.accepting());
    assert_eq!(h.accepts(), 1);
    assert_eq!(h.text(), "start();\nalpha;\nx");
    h.shutdown();
}

#[gpui::test]
fn complete_statement_runs_before_input_flushes_an_immediate_accept(cx: &mut TestAppContext) {
    let source = "start();\na";
    let mut h = Harness::with_resolve(cx, source, true, false);
    h.caret(source.len());
    h.open();
    h.owner.update_in(&mut h.v, |view, window, cx| {
        view.editor_command(
            crate::state::actions::ActionId::CompleteStatement,
            window,
            cx,
        );
        view.replace_text_in_range(None, "x", window, cx);
    });
    h.v.run_until_parked();
    assert_eq!(h.accepts(), 1);
    assert_eq!(h.text(), "start();\nalpha;\nx");
    h.shutdown();
}

#[gpui::test]
fn complete_statement_waits_for_the_tree_when_typing_is_ahead_of_it(cx: &mut TestAppContext) {
    let source = "start();\na";
    let mut h = Harness::with_resolve(cx, source, true, false);
    h.caret(source.len());
    h.open();
    h.owner.update_in(&mut h.v, |view, window, cx| {
        view.replace_text_in_range(None, "l", window, cx);
        let doc = view.documents.active().unwrap();
        assert!(doc.syntax.tree(doc.version).is_none());
        assert!(doc.completion.showing.is_some());
        view.editor_command(
            crate::state::actions::ActionId::CompleteStatement,
            window,
            cx,
        );
    });
    h.until(|v| {
        let doc = v.documents.active().unwrap();
        doc.completion.pending.is_none() && doc.syntax.pending_command.is_none()
    });
    assert_eq!(h.accepts(), 1);
    let expected = "start();\nalpha;\n";
    assert_eq!(h.text(), expected);
    assert_eq!(
        h.selections(),
        tempest_text::SelectionSet::caret(expected.len())
    );
    h.undo();
    assert_eq!(h.text(), "start();\nal");
    h.shutdown();
}

#[path = "postfix_tests.rs"]
mod postfix_tests;
