use crate::{
    foundation::Foundation,
    state::{
        lsp::tests::{Fixture, runtime},
        theme::Appearance,
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{Entity, EntityInputHandler, TestAppContext, VisualTestContext};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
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
        let source = std::fs::read_to_string(&script).unwrap()
            .replace("capabilities={}", if capability { "capabilities={'signatureHelpProvider':dict(triggerCharacters=[chr(40), chr(44)], retriggerCharacters=[chr(59)])}" } else { "capabilities={}" })
            .replace("    if method == 'shutdown':", r#"    if method == 'textDocument/signatureHelp':
        mode = open(log + '.mode').read() if os.path.exists(log + '.mode') else 'normal'
        if mode == 'error': send(dict(id=message['id'], error=dict(code=-32603,message=mode)))
        elif mode == 'null': send(dict(id=message['id'], result=None))
        elif mode == 'long': send(dict(id=message['id'], result=dict(signatures=[dict(label='f(x: number)', parameters=[dict(label=[2,11], documentation='p' * INPUT_LIMIT)], documentation='signature docs')], activeSignature=0, activeParameter=0)))
        elif mode == 'lines': send(dict(id=message['id'], result=dict(signatures=[dict(label='f(x: number)', parameters=[dict(label=[2,11], documentation=dict(kind='markdown', value='p\n' * LINE_LIMIT))], documentation=dict(kind='markdown', value='signature docs'))], activeSignature=0, activeParameter=0)))
        elif mode != 'hold': send(dict(id=message['id'], result=dict(signatures=[dict(label='f(x: number)', parameters=[dict(label=[2,11], documentation='parameter docs')], documentation='signature docs')], activeSignature=0, activeParameter=0)))
    if method == 'shutdown':"#)
            .replace("INPUT_LIMIT", &crate::state::markdown::INPUT_LIMIT.to_string())
            .replace("LINE_LIMIT", &crate::state::markdown::LINE_LIMIT.to_string());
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
                "signature integration did not settle: {:?}",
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
            .filter(|m| m["method"] == "textDocument/signatureHelp")
            .count()
    }
    fn shutdown(&mut self) {
        if let Some(session) = self.owner.update(&mut self.v, |view, _| {
            view.take_language_server_for_shutdown()
        }) {
            runtime().block_on(session.shutdown());
        }
        self.v.run_until_parked();
    }
    fn shown(&self) -> bool {
        self.owner
            .read_with(&self.v, |view, _| view.signature.showing.is_some())
    }
    fn open(&mut self) {
        self.owner
            .update(&mut self.v, |view, cx| assert!(view.signature_help(cx)));
        self.until(|view| view.signature.showing.is_some());
    }
    fn mode(&mut self, mode: &str) {
        std::fs::write(self.fixture.log.with_extension("jsonl.mode"), mode).unwrap();
    }
    fn frame(&mut self) {
        self.v.update(|window, app| {
            self.owner.update(app, |view, cx| {
                view.sync_signature(window, cx);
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
    fn last_context(&self) -> serde_json::Value {
        self.fixture
            .messages()
            .into_iter()
            .rev()
            .find(|m| m["method"] == "textDocument/signatureHelp")
            .unwrap()["params"]["context"]
            .clone()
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

#[gpui::test]
fn typing_an_open_paren_requests_signature_help(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f", true);
    h.caret(1);
    h.v.simulate_input("(");
    h.until(|v| v.signature.showing.is_some());
    assert_eq!(h.requests(), 1);
    assert_eq!(h.last_context()["triggerCharacter"], "(");
    h.shutdown();
}
#[gpui::test]
fn typing_a_comma_with_the_popup_open_sends_one_request(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.caret(2);
    h.open();
    h.v.simulate_input(",");
    h.until(|v| v.signature_request.is_none());
    assert_eq!(h.requests(), 2);
    assert_eq!(h.last_context()["triggerCharacter"], ",");
    h.shutdown();
}
#[gpui::test]
fn auto_closed_paren_requests_at_the_caret_between_the_pair(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f", true);
    h.caret(1);
    h.v.simulate_input("(");
    h.until(|v| v.signature.showing.is_some());
    assert_eq!(h.text(), "f()");
    let m = h.fixture.messages();
    let request = m
        .iter()
        .find(|m| m["method"] == "textDocument/signatureHelp")
        .unwrap();
    assert_eq!(request["params"]["position"]["character"], 2);
    h.shutdown();
}
#[gpui::test]
fn typing_over_an_auto_closed_paren_notes_no_trigger(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f", true);
    h.caret(1);
    h.v.simulate_input("(");
    h.until(|v| v.signature_request.is_none() && v.signature.showing.is_some());
    let committed = h.v.update(|window, app| {
        h.owner.update(app, |v, cx| {
            v.replace_text_in_range(None, ")", window, cx);
            v.signature.committed
        })
    });
    assert_eq!(h.text(), "f()");
    assert_eq!(committed, None);
    h.shutdown();
}
#[gpui::test]
fn a_character_outside_the_trigger_set_requests_nothing(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "", true);
    h.v.simulate_input("x");
    h.frame();
    assert_eq!(h.requests(), 0);
    assert!(!h.shown());
    h.shutdown();
}
#[gpui::test]
fn typing_a_paren_in_the_find_field_requests_nothing(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f", true);
    let notes = crate::state::signature::NOTE_CALLS.with(|count| count.get());
    h.v.simulate_keystrokes("cmd-f");
    h.v.simulate_input("x");
    assert_eq!(
        h.owner
            .read_with(&h.v, |v, _| v.text_target().unwrap().buffer.serialize()),
        "x"
    );
    h.compose("việ");
    h.v.simulate_input("việ(");
    h.frame();
    assert_eq!(h.text(), "f");
    assert_eq!(h.requests(), 0);
    assert_eq!(
        crate::state::signature::NOTE_CALLS.with(|count| count.get()),
        notes
    );
    assert!(
        h.owner
            .read_with(&h.v, |v, _| v.signature.committed.is_none())
    );
    h.shutdown();
}
#[gpui::test]
fn typing_a_paren_in_a_picker_query_requests_nothing(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f", true);
    h.v.simulate_keystrokes("cmd-p");
    h.v.simulate_input("(");
    h.frame();
    assert_eq!(h.text(), "f");
    assert_eq!(h.requests(), 0);
    h.shutdown();
}
#[gpui::test]
fn parameter_hints_setting_off_stops_the_automatic_trigger_only(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f", true);
    h.owner
        .update(&mut h.v, |v, _| v.settings.parameter_hints = false);
    h.v.simulate_input("(");
    h.frame();
    assert_eq!(h.requests(), 0);
    h.open();
    assert!(h.shown());
    h.shutdown();
}
#[gpui::test]
fn manual_signature_help_works_in_a_read_only_document(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.owner.update(&mut h.v, |v, _| {
        v.documents
            .get_mut(v.documents.active.unwrap())
            .unwrap()
            .read_only_reason = Some("Dependency".into())
    });
    h.open();
    assert_eq!(h.last_context()["triggerKind"], 1);
    h.shutdown();
}
#[gpui::test]
fn manual_signature_help_runs_a_pending_syntax_command_first(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.caret(1);
    h.pending();
    h.open();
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
fn the_automatic_request_waits_while_a_syntax_command_is_pending(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f", true);
    h.caret(1);
    h.v.simulate_input("x");
    assert_eq!(h.text(), "fx");
    h.pending();
    h.owner.update(&mut h.v, |v, _| {
        v.signature.seen = None;
        v.signature.note("(", 2);
    });
    h.frame();
    assert_eq!(h.requests(), 0);
    assert!(h.owner.read_with(&h.v, |v, _| {
        v.documents
            .active()
            .unwrap()
            .syntax
            .pending_command
            .is_some()
    }));
    h.owner
        .update(&mut h.v, |v, cx| v.flush_pending_command(cx));
    h.frame();
    h.until(|v| v.signature.showing.is_some());
    h.shutdown();
}
#[gpui::test]
fn unmarking_document_triggers_requests_once_and_line_inputs_are_never_noted(
    cx: &mut TestAppContext,
) {
    for open in [false, true] {
        let mut h = Harness::new(cx, "f", true);
        h.caret(1);
        if open {
            h.open();
        }
        let requests = h.requests();
        let notes = crate::state::signature::NOTE_CALLS.with(|n| n.get());
        let trigger = if open { "," } else { "(" };
        h.compose(trigger);
        h.compose(trigger);
        assert_eq!(h.requests(), requests);
        assert_eq!(crate::state::signature::NOTE_CALLS.with(|n| n.get()), notes);
        h.v.update(|window, app| h.owner.update(app, |v, cx| v.unmark_text(window, cx)));
        assert_eq!(
            crate::state::signature::NOTE_CALLS.with(|n| n.get()),
            notes + 1
        );
        h.frame();
        h.until(|v| v.signature_request.is_none() && v.signature.showing.is_some());
        assert_eq!(h.text(), format!("f{trigger}"));
        assert_eq!(h.requests(), requests + 1);
        assert_eq!(h.last_context()["triggerCharacter"], trigger);
        assert_eq!(h.last_context()["isRetrigger"], open);
        h.frame();
        assert_eq!(h.requests(), requests + 1);
        h.shutdown();
    }
    for keys in ["cmd-f", "cmd-p"] {
        let mut h = Harness::new(cx, "f", true);
        h.v.simulate_keystrokes(keys);
        let notes = crate::state::signature::NOTE_CALLS.with(|n| n.get());
        h.compose("(");
        h.v.update(|window, app| h.owner.update(app, |v, cx| v.unmark_text(window, cx)));
        h.frame();
        assert_eq!(h.requests(), 0);
        assert_eq!(crate::state::signature::NOTE_CALLS.with(|n| n.get()), notes);
        assert_eq!(h.text(), "f");
        h.shutdown();
    }
}
#[gpui::test]
fn marked_text_sends_no_signature_request(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "", true);
    h.v.simulate_input("f");
    assert_eq!(h.text(), "f");
    h.compose("(");
    assert_eq!(h.requests(), 0);
    assert!(!h.shown());
    h.shutdown();
}
#[gpui::test]
fn committing_a_composition_that_ends_in_a_paren_requests_once(cx: &mut TestAppContext) {
    for split in [false, true] {
        let mut h = Harness::new(cx, "", true);
        h.v.simulate_input("f");
        assert_eq!(h.text(), "f");
        h.compose("việ");
        if split {
            h.v.simulate_input("việ");
            h.v.simulate_input("(");
        } else {
            h.v.simulate_input("việ(");
        }
        h.until(|v| v.signature.showing.is_some());
        assert_eq!(h.requests(), 1);
        h.shutdown();
    }
}
#[gpui::test]
fn a_commit_triggers_only_while_the_caret_stays_after_the_committed_text(cx: &mut TestAppContext) {
    for moved in [true, false] {
        let mut h = Harness::new(cx, "f x", true);
        h.caret(1);
        let requests = h.requests();
        h.compose("(");
        // A click commits the marked text, then places the caret.
        h.owner.update(&mut h.v, |v, cx| {
            v.commit_composition();
            if moved {
                v.select_at(4, false, false, cx);
            }
        });
        h.frame();
        h.until(|v| v.signature_request.is_none());
        assert_eq!(h.text(), "f( x");
        if moved {
            assert_eq!(h.requests(), requests);
            assert!(!h.shown());
        } else {
            h.until(|v| v.signature.showing.is_some());
            assert_eq!(h.requests(), requests + 1);
            assert_eq!(h.last_context()["triggerCharacter"], "(");
        }
        h.shutdown();
    }
}
#[gpui::test]
fn an_open_popup_stays_unchanged_during_a_composition(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.caret(2);
    h.open();
    h.v.simulate_input("x");
    h.until(|v| v.signature_request.is_none());
    let before = h.owner.read_with(&h.v, |v, _| {
        v.signature.showing.as_ref().unwrap().help.clone()
    });
    let requests = h.requests();
    h.compose("tiế");
    assert!(h.shown());
    assert_eq!(h.requests(), requests);
    assert!(h.owner.read_with(&h.v, |v, _| Arc::ptr_eq(
        &before,
        &v.signature.showing.as_ref().unwrap().help
    )));
    h.shutdown();
}
#[gpui::test]
fn backspace_reconstruction_inside_a_call_keeps_the_popup_and_yields_tiếng(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, "f()", true);
    h.caret(2);
    h.open();
    h.v.simulate_keystrokes("t i e backspace");
    h.v.simulate_input("ê");
    h.v.simulate_keystrokes("n backspace backspace e->ến g");
    assert_eq!(h.text(), "f(tiếng)");
    assert!(h.shown());
    h.shutdown();
}
#[gpui::test]
fn plain_letters_with_the_popup_open_reach_the_document_unchanged(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.caret(2);
    h.open();
    h.v.simulate_input("hello");
    assert_eq!(h.text(), "f(hello)");
    assert!(h.shown());
    h.shutdown();
}
#[gpui::test]
fn a_retrigger_carries_the_help_that_is_showing(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.caret(2);
    h.open();
    let raw = h.owner.read_with(&h.v, |v, _| {
        v.signature.showing.as_ref().unwrap().help.raw.clone()
    });
    h.v.simulate_input("x");
    h.until(|v| v.signature_request.is_none());
    assert_eq!(h.last_context()["activeSignatureHelp"], raw);
    assert_eq!(h.last_context()["isRetrigger"], true);
    h.shutdown();
}
#[gpui::test]
fn a_retrigger_character_is_sent_as_a_character_trigger(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.caret(2);
    h.open();
    h.v.simulate_input(";");
    h.until(|v| v.signature_request.is_none());
    assert_eq!(h.last_context()["triggerKind"], 2);
    assert_eq!(h.last_context()["triggerCharacter"], ";");
    h.shutdown();
}
#[gpui::test]
fn the_popup_keeps_its_content_until_the_next_answer(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.caret(2);
    h.open();
    h.mode("hold");
    h.v.simulate_input("x");
    h.frame();
    assert!(h.shown());
    assert!(
        h.owner
            .read_with(&h.v, |v, _| v.signature_request.is_some())
    );
    h.shutdown();
}
#[gpui::test]
fn an_empty_answer_closes_the_popup(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.open();
    h.mode("null");
    h.v.simulate_input("x");
    h.until(|v| v.signature_request.is_none());
    assert!(!h.shown());
    h.shutdown();
}
#[gpui::test]
fn moving_the_caret_out_of_the_call_closes_the_popup(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f() other", true);
    h.caret(2);
    h.open();
    h.mode("null");
    h.caret(8);
    h.until(|v| v.signature_request.is_none());
    assert!(!h.shown());
    h.shutdown();
}
#[gpui::test]
fn a_failed_request_leaves_the_popup_as_it_was(cx: &mut TestAppContext) {
    for mode in ["error", "hold"] {
        let mut h = Harness::new(cx, "f()", true);
        h.caret(2);
        h.open();
        let before = h.owner.read_with(&h.v, |v, _| {
            v.signature.showing.as_ref().unwrap().help.clone()
        });
        h.mode(mode);
        h.v.simulate_input("x");
        h.until(|v| v.signature_request.is_none());
        assert!(h.shown());
        assert!(h.owner.read_with(&h.v, |v, _| Arc::ptr_eq(
            &before,
            &v.signature.showing.as_ref().unwrap().help
        )));
        h.shutdown();
    }
}

#[gpui::test]
fn escape_closes_the_popup_and_keeps_the_find_bar_open(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.v.simulate_keystrokes("cmd-f");
    h.v.update(|w, app| h.owner.update(app, |v, cx| v.focus_editor(w, cx)));
    h.open();
    h.v.simulate_keystrokes("escape");
    assert!(!h.shown());
    assert!(h.owner.read_with(&h.v, |v, _| v.find_open()));
    h.shutdown();
}
#[gpui::test]
fn opening_a_picker_closes_the_popup(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.open();
    h.v.simulate_keystrokes("cmd-p");
    h.frame();
    assert!(!h.shown());
    h.shutdown();
}
#[gpui::test]
fn a_second_caret_closes_the_popup(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.open();
    h.owner.update(&mut h.v, |v, cx| {
        v.documents
            .get_mut(v.documents.active.unwrap())
            .unwrap()
            .selections
            .selections
            .push(tempest_text::Selection::caret(2));
        cx.notify();
    });
    h.frame();
    assert!(!h.shown());
    h.shutdown();
}
#[gpui::test]
fn server_stop_closes_the_popup(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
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
    assert!(!h.shown());
    h.shutdown();
}
#[gpui::test]
fn restart_closes_the_popup(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.open();
    h.owner
        .update(&mut h.v, |v, cx| assert!(v.restart_language_server(cx)));
    assert!(!h.shown());
    h.shutdown();
}
#[gpui::test]
fn focus_leaving_the_editor_closes_the_popup(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.open();
    h.v.simulate_keystrokes("cmd-f");
    h.frame();
    assert!(!h.shown());
    h.shutdown();
}
#[gpui::test]
fn showing_the_caret_hover_card_closes_the_popup(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.open();
    h.owner.update(&mut h.v, |v, _| {
        let doc = v.documents.active().unwrap();
        let key = crate::state::hover::WordKey {
            document: doc.id,
            version: doc.version,
            range: 0..0,
            selections: doc.selections.clone(),
        };
        v.diagnostic_hover.show_at_caret(None, Some(key), 0);
    });
    h.frame();
    assert!(!h.shown());
    h.shutdown();
}
#[test]
fn shift_cmd_space_is_bound_to_signature_help() {
    let spec = crate::state::actions::ActionId::SignatureHelp.spec();
    assert!(spec.is_built());
    assert_eq!(spec.shortcut.unwrap().keystroke(), "shift-cmd-space");
}
#[test]
fn shortcut_text_names_the_space_key() {
    assert_eq!(
        crate::state::actions::ActionId::SignatureHelp
            .spec()
            .shortcut
            .unwrap()
            .text(),
        "⇧⌘Space"
    );
}

#[gpui::test]
fn each_edit_re_requests_and_only_the_latest_answer_is_shown(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.caret(2);
    h.open();
    let old = h
        .owner
        .read_with(&h.v, |v, _| v.signature.showing.as_ref().unwrap().clone());
    h.v.simulate_input("x");
    h.until(|v| v.signature_request.is_none());
    h.v.simulate_input("y");
    h.until(|v| v.signature_request.is_none());
    assert_eq!(h.requests(), 3);
    h.owner.update(&mut h.v, |v, _| {
        assert!(!v.accept_signature(old.ticket.clone(), Some(old)));
        assert_eq!(
            v.signature.showing.as_ref().unwrap().ticket.version,
            v.documents.active().unwrap().version
        );
    });
    h.shutdown();
}
#[gpui::test]
fn an_answer_for_an_older_version_is_dropped(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.caret(2);
    h.open();
    let old = h
        .owner
        .read_with(&h.v, |v, _| v.signature.showing.as_ref().unwrap().clone());
    h.mode("hold");
    h.v.simulate_input("x");
    h.owner.update(&mut h.v, |v, _| {
        assert!(!v.accept_signature(old.ticket.clone(), Some(old)))
    });
    h.shutdown();
}
#[gpui::test]
fn one_request_is_in_flight_and_the_newest_waits(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.caret(2);
    h.open();
    h.mode("hold");
    h.v.simulate_input("x");
    h.v.update(|window, app| {
        h.owner.update(app, |v, cx| {
            v.replace_text_in_range(None, "y", window, cx);
            v.sync_signature(window, cx);
            assert!(v.signature_request.is_some());
            assert!(v.signature.queued.is_some());
            v.replace_text_in_range(None, "z", window, cx);
            v.sync_signature(window, cx);
            assert_eq!(
                v.signature.queued.as_ref().unwrap().ticket.version,
                v.documents.active().unwrap().version
            );
        })
    });
    h.frame();
    h.until(|v| v.signature.queued.is_none());
    let messages = h.fixture.messages();
    let positions: Vec<_> = messages
        .iter()
        .filter(|m| m["method"] == "textDocument/signatureHelp")
        .map(|m| m["params"]["position"]["character"].as_u64().unwrap())
        .collect();
    assert!(
        !positions.contains(&4),
        "the superseded middle version was sent: {positions:?}"
    );
    h.shutdown();
}
#[gpui::test]
fn popup_sits_above_the_caret_line(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, &"f()\n".repeat(50), true);
    h.caret(40);
    h.open();
    let panel = h.v.debug_bounds("signature-help").unwrap();
    h.v.update(|w, app| {
        h.owner.read_with(app, |v, cx| {
            let (_, area) = v.input.bounds.unwrap();
            let anchor = v.input_range_bounds(40..40, area, w, cx).unwrap();
            assert!(panel.bottom() <= anchor.top());
        })
    });
    h.shutdown();
}
#[gpui::test]
fn popup_flips_below_on_the_first_visible_line(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.open();
    let panel = h.v.debug_bounds("signature-help").unwrap();
    h.v.update(|w, app| {
        h.owner.read_with(app, |v, cx| {
            let (_, area) = v.input.bounds.unwrap();
            let anchor = v.input_range_bounds(0..0, area, w, cx).unwrap();
            assert!(panel.top() >= anchor.bottom());
        })
    });
    h.shutdown();
}
#[gpui::test]
fn active_parameter_is_the_only_emphasised_run(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.open();
    crate::signature::LABEL_RUNS.with(|r| r.borrow_mut().clear());
    h.frame();
    crate::signature::LABEL_RUNS.with(|runs| {
        let runs = runs.borrow();
        assert!(!runs.is_empty());
        let a = ThemeAdapter::new(Appearance::Dark);
        assert_eq!(
            runs.iter()
                .filter(|r| r.font.weight == gpui::FontWeight::SEMIBOLD)
                .count(),
            1
        );
        assert!(
            runs.iter()
                .all(|r| if r.font.weight == gpui::FontWeight::SEMIBOLD {
                    r.color == color(a.theme.color.text_primary)
                } else {
                    r.color == color(a.theme.color.text_secondary)
                })
        );
    });
    h.shutdown();
}
#[gpui::test]
fn second_signature_shows_two_of_three(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.open();
    h.owner.update(&mut h.v, |v, cx| {
        let showing = v.signature.showing.as_mut().unwrap();
        let help = Arc::make_mut(&mut showing.help);
        help.signatures = vec![help.signatures[0].clone(); 3];
        help.active_signature = 1;
        assert_eq!(
            crate::state::signature::counter(help).as_deref(),
            Some("2 of 3")
        );
        cx.notify();
    });
    h.v.run_until_parked();
    assert!(h.v.debug_bounds("signature-counter").is_some());
    h.shutdown();
}
#[gpui::test]
fn accepted_signature_label_edges_are_reused_across_frames(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    let before = crate::state::signature::LABEL_LAYOUTS.with(|n| n.get());
    h.open();
    let accepted = crate::state::signature::LABEL_LAYOUTS.with(|n| n.get());
    assert_eq!(accepted, before + 1);
    for _ in 0..5 {
        h.frame();
    }
    assert_eq!(
        crate::state::signature::LABEL_LAYOUTS.with(|n| n.get()),
        accepted,
        "signature paint recomputed label graphemes"
    );
    h.shutdown();
}
#[gpui::test]
fn one_signature_shows_no_counter(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.open();
    assert!(h.v.debug_bounds("signature-counter").is_none());
    h.shutdown();
}
#[gpui::test]
fn a_parameter_label_with_vietnamese_text_is_emphasised_on_grapheme_boundaries(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, "f()", true);
    h.open();
    h.owner.update(&mut h.v, |v, cx| {
        let help = Arc::make_mut(&mut v.signature.showing.as_mut().unwrap().help);
        help.signatures[0].label = "f(e\u{0302}\u{0301}: string)".into();
        help.signatures[0].parameters[0].label = 3..7;
        assert_eq!(crate::state::signature::active_range(help), 2..7);
        let showing = v.signature.showing.as_mut().unwrap();
        showing.label = crate::state::signature::label_layout(&showing.help);
        cx.notify();
    });
    h.frame();
    h.shutdown();
}
#[gpui::test]
fn parameter_documentation_comes_before_signature_documentation(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.open();
    let first = h.v.debug_bounds("signature-help").unwrap();
    h.owner.read_with(&h.v, |v, _| {
        use crate::state::markdown::{Block, Inline};
        let showing = v.signature.showing.as_ref().unwrap();
        assert_eq!(
            showing.parameter.blocks,
            vec![Block::Paragraph(vec![Inline::Text(
                "parameter docs".into()
            )])]
        );
        assert_eq!(
            showing.documentation.blocks,
            vec![Block::Paragraph(vec![Inline::Text(
                "signature docs".into()
            )])]
        );
    });
    assert!(first.size.height > length(0.));
    assert!(
        h.v.debug_bounds("signature-parameter-docs")
            .unwrap()
            .bottom()
            <= h.v.debug_bounds("signature-docs").unwrap().top()
    );
    h.shutdown();
}
#[gpui::test]
fn both_documentations_of_one_reply_share_one_input_cap(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.mode("long");
    h.open();
    h.owner.read_with(&h.v, |v, _| {
        let showing = v.signature.showing.as_ref().unwrap();
        assert!(!showing.parameter.blocks.is_empty());
        assert!(showing.documentation.blocks.is_empty());
        assert!(showing.documentation.truncated);
    });
    h.shutdown();
}
#[gpui::test]
fn both_documentations_of_one_reply_share_one_line_cap(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.mode("lines");
    h.open();
    h.owner.read_with(&h.v, |v, _| {
        let showing = v.signature.showing.as_ref().unwrap();
        assert!(!showing.parameter.blocks.is_empty());
        assert!(!showing.parameter.truncated);
        assert!(showing.documentation.blocks.is_empty());
        assert!(showing.documentation.truncated);
    });
    h.shutdown();
}
#[gpui::test]
fn leaving_the_document_closes_the_popup(cx: &mut TestAppContext) {
    for cause in ["tab", "switcher", "quick-open", "close", "jump"] {
        let mut h = Harness::new(cx, "f()", true);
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
        assert!(!h.shown(), "{cause}");
        h.shutdown();
    }
}

#[gpui::test]
fn a_tall_signature_panel_scrolls_inside_the_available_editor_room(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, &"f()\n".repeat(50), true);
    h.v.simulate_resize(gpui::size(length(800.), length(480.)));
    h.v.run_until_parked();
    let byte = h.owner.read_with(&h.v, |view, cx| {
        ((f32::from(view.input.bounds.unwrap().1.size.height)
            / cx.global::<ThemeAdapter>().scales.typography.code_md.line
            / 2.) as usize)
            * 4
    });
    h.caret(byte);
    h.open();
    h.owner.update(&mut h.v, |view, cx| {
        view.signature.showing.as_mut().unwrap().documentation =
            futures::executor::block_on(crate::state::markdown::parse(vec![
                tempest_lsp::hover::Markup {
                    kind: tempest_lsp::hover::MarkupKind::PlainText,
                    text: "documentation\n".repeat(100),
                },
            ]));
        cx.notify();
    });
    h.v.run_until_parked();
    let panel = h.v.debug_bounds("signature-help").unwrap();
    h.v.update(|window, app| {
        h.owner.read_with(app, |view, cx| {
            let (_, bounds) = view.input.bounds.unwrap();
            let caret = view
                .input_range_bounds(byte..byte, bounds, window, cx)
                .unwrap();
            let anchor = crate::state::tooltip::Rect {
                x: caret.origin.x.into(),
                y: caret.origin.y.into(),
                width: caret.size.width.into(),
                height: caret.size.height.into(),
            };
            let area = view.hover_editor_area().unwrap();
            let a = cx.global::<ThemeAdapter>();
            let room = [
                crate::state::anchored::Side::Above,
                crate::state::anchored::Side::Below,
            ]
            .map(|side| {
                crate::state::anchored::room(
                    anchor,
                    area,
                    side,
                    a.scales.metric.anchored_gap,
                    a.scales.space.step_2,
                )
            })
            .into_iter()
            .fold(0., f32::max);
            assert!(
                room < a.scales.metric.hovercard_max_height,
                "test must exercise constrained room"
            );
            assert!(
                f32::from(panel.size.height) <= room,
                "panel {} exceeds room {room}",
                panel.size.height
            );
            assert!(view.signature_scroll.max_offset().y > length(0.));
        })
    });
    h.shutdown();
}

#[gpui::test]
fn closing_the_tab_with_a_request_in_flight_keeps_signature_help_working(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    let first = h.owner.read_with(&h.v, |v, _| v.documents.active.unwrap());
    let other = h.fixture.root.join("b.ts");
    std::fs::write(&other, "g()").unwrap();
    h.owner
        .update(&mut h.v, |v, cx| v.open_document(other.clone(), cx));
    let expected = std::fs::canonicalize(&other).unwrap();
    h.until(|v| {
        v.documents
            .active()
            .is_some_and(|d| d.path == expected && d.buffer.is_some())
    });
    h.v.update(|w, app| h.owner.update(app, |v, cx| v.switch_document(first, w, cx)));
    h.caret(2);
    h.mode("hold");
    h.owner
        .update(&mut h.v, |v, cx| assert!(v.signature_help(cx)));
    let deadline = Instant::now() + Duration::from_secs(8);
    while h.requests() == 0 {
        assert!(
            Instant::now() < deadline,
            "held request never reached the server"
        );
        h.v.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    let held = h.requests();
    h.owner.update(&mut h.v, |v, cx| v.close_tab_action(cx));
    h.until(|v| v.documents.active().is_some_and(|d| d.path == expected));
    h.mode("normal");
    h.caret(2);
    h.open();
    assert_eq!(h.requests(), held + 1);
    h.shutdown();
}
#[gpui::test]
fn text_after_inline_code_flows_on_with_the_link_that_follows_it(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.open();
    let documentation = futures::executor::block_on(crate::state::markdown::parse(vec![
        tempest_lsp::hover::Markup {
            kind: tempest_lsp::hover::MarkupKind::Markdown,
            text: format!("`load` {} [ref](https://example.test)", "word ".repeat(40)),
        },
    ]));
    h.owner.update(&mut h.v, |view, cx| {
        let showing = view.signature.showing.as_mut().unwrap();
        showing.parameter = Default::default();
        showing.documentation = documentation;
        cx.notify();
    });
    h.frame();
    let docs = h.v.debug_bounds("signature-docs").unwrap();
    let link = h
        .owner
        .read_with(&h.v, |view, _| view.tooltips.bounds_for("signature-link-2"))
        .unwrap();
    assert!(
        length(link.x) > docs.left(),
        "the link follows the last word instead of starting its own line: {link:?} in {docs:?}"
    );
    h.shutdown();
}
#[gpui::test]
fn a_right_click_on_a_signature_link_does_not_open_it(cx: &mut TestAppContext) {
    use crate::hover::OPENED_LINKS;
    use gpui::{Modifiers, MouseButton, point};
    let mut h = Harness::new(cx, "f()", true);
    h.open();
    let documentation = futures::executor::block_on(crate::state::markdown::parse(vec![
        tempest_lsp::hover::Markup {
            kind: tempest_lsp::hover::MarkupKind::Markdown,
            text: "[safe](https://example.test)".into(),
        },
    ]));
    h.owner.update(&mut h.v, |view, cx| {
        let showing = view.signature.showing.as_mut().unwrap();
        showing.parameter = Default::default();
        showing.documentation = documentation;
        cx.notify();
    });
    h.frame();
    let link = h
        .owner
        .read_with(&h.v, |view, _| view.tooltips.bounds_for("signature-link-0"))
        .unwrap();
    let link = point(
        length(link.x + link.width / 2.),
        length(link.y + link.height / 2.),
    );
    OPENED_LINKS.with(|links| links.borrow_mut().clear());
    h.v.simulate_mouse_move(link, None, Modifiers::default());
    h.v.simulate_mouse_down(link, MouseButton::Right, Modifiers::default());
    h.v.simulate_mouse_up(link, MouseButton::Right, Modifiers::default());
    OPENED_LINKS.with(|links| assert!(links.borrow().is_empty(), "{:?}", links.borrow()));
    h.v.simulate_click(link, Modifiers::default());
    OPENED_LINKS.with(|links| assert_eq!(*links.borrow(), ["https://example.test"]));
    h.shutdown();
}
#[gpui::test]
fn a_signature_link_requires_a_left_press_and_a_left_release(cx: &mut TestAppContext) {
    use crate::hover::OPENED_LINKS;
    use gpui::{Modifiers, MouseButton, point};
    let mut h = Harness::new(cx, "f()", true);
    h.open();
    let documentation = futures::executor::block_on(crate::state::markdown::parse(vec![
        tempest_lsp::hover::Markup {
            kind: tempest_lsp::hover::MarkupKind::Markdown,
            text: "[safe](https://example.test) [other](https://example.test/other)".into(),
        },
    ]));
    h.owner.update(&mut h.v, |view, cx| {
        let showing = view.signature.showing.as_mut().unwrap();
        showing.parameter = Default::default();
        showing.documentation = documentation;
        cx.notify();
    });
    h.frame();
    let link = h
        .owner
        .read_with(&h.v, |view, _| view.tooltips.bounds_for("signature-link-0"))
        .unwrap();
    let link = point(
        length(link.x + link.width / 2.),
        length(link.y + link.height / 2.),
    );
    let other = h
        .owner
        .read_with(&h.v, |view, _| view.tooltips.bounds_for("signature-link-3"))
        .unwrap();
    let other = point(
        length(other.x + other.width / 2.),
        length(other.y + other.height / 2.),
    );
    h.v.simulate_mouse_move(link, None, Modifiers::default());
    for (press, release, end, opens) in [
        (MouseButton::Right, MouseButton::Left, link, false),
        (MouseButton::Left, MouseButton::Right, link, false),
        (MouseButton::Left, MouseButton::Left, other, false),
        (MouseButton::Left, MouseButton::Left, link, true),
    ] {
        OPENED_LINKS.with(|links| links.borrow_mut().clear());
        h.v.simulate_mouse_down(link, press, Modifiers::default());
        h.v.simulate_mouse_up(end, release, Modifiers::default());
        OPENED_LINKS.with(|links| {
            let expected = if opens {
                vec!["https://example.test"]
            } else {
                vec![]
            };
            assert_eq!(
                *links.borrow(),
                expected,
                "{press:?} press + {release:?} release"
            );
        });
    }
    h.shutdown();
}
#[gpui::test]
fn a_long_bold_run_in_signature_documentation_wraps_inside_its_paragraph(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "f()", true);
    h.open();
    let a = ThemeAdapter::new(crate::state::theme::Appearance::Dark);
    let t = &a.scales.typography;
    let (units, width) = crate::hover_tests::two_line_text(
        &mut h.v,
        ("Use load ", a.font(false, &t.ui_sm, false)),
        ("cached session ", a.font(false, &t.ui_sm_strong, false)),
        t.ui_sm.size,
        crate::hover_tests::content_width(&a, a.scales.metric.signature_max_width),
    );
    let documentation = futures::executor::block_on(crate::state::markdown::parse(vec![
        tempest_lsp::hover::Markup {
            kind: tempest_lsp::hover::MarkupKind::Markdown,
            text: format!("Use `load` **{}**", units.trim_end()),
        },
    ]));
    h.owner.update(&mut h.v, |view, cx| {
        let showing = view.signature.showing.as_mut().unwrap();
        showing.parameter = Default::default();
        showing.documentation = documentation;
        cx.notify();
    });
    h.frame();
    let docs = h.v.debug_bounds("signature-docs").unwrap();
    crate::hover_tests::assert_two_lines(docs, width, t.ui_sm.line);
    h.shutdown();
}
