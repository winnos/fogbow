use crate::{
    foundation::Foundation,
    state::{
        folds::Fold,
        lsp::{
            Command, Event,
            tests::{Fixture, runtime},
        },
        settings::Settings,
        theme::Appearance,
    },
    theme_adapter::{ThemeAdapter, color},
};
use gpui::{Entity, EntityInputHandler, TestAppContext, VisualTestContext};
use serde_json::{Value, json};
use std::{
    fs,
    time::{Duration, Instant},
};
use tempest_text::{EditCommand, EditKind};

const HINT: &str = "textDocument/inlayHint";
const CONFIGURE: &str = "workspace/didChangeConfiguration";
const SAVE: &str = "textDocument/didSave";

struct Harness {
    fixture: Fixture,
    owner: Entity<Foundation>,
    visual: VisualTestContext,
}

impl Harness {
    fn new(cx: &mut TestAppContext, text: &str, name: &str, capable: bool, trust: bool) -> Self {
        cx.executor().allow_parking();
        let fixture = Fixture::new(false);
        let script = fs::read_to_string(&fixture.server).unwrap();
        let script = if capable {
            script.replace("capabilities={}", "capabilities={'inlayHintProvider':True}")
        } else {
            script
        };
        let script = script.replace("while True:\n    length = None", "held = []\nwhile True:\n    length = None")
            .replace("    if method == 'textDocument/didSave':\n", r#"    if method == 'textDocument/inlayHint':
        mode = open(log + '.mode').read() if os.path.exists(log + '.mode') else 'normal'
        with open(log + '.answer') as answer: result = json.load(answer)
        def position(p): return p['line'], p['character']
        window = message['params']['range']
        result = [hint for hint in result if position(window['start']) <= position(hint['position']) <= position(window['end'])]
        if mode == 'timeout':
            held.append((message['id'], result))
        elif mode == 'error' or (mode == 'error-later-run' and window['start']['line'] > 0):
            send(dict(id=message['id'], error=dict(code=-32603, message='No Project')))
        else:
            send(dict(id=message['id'], result=result))
    if method == 'textDocument/didSave':
        if os.path.exists(log + '.refresh'):
            os.unlink(log + '.refresh')
            send(dict(id='refresh-hints', method='workspace/inlayHint/refresh'))
        for request_id, result in held:
            send(dict(id=request_id, result=result))
        held.clear()
    if method == 'unused-save':
"#);
        fs::write(&fixture.server, script).unwrap();
        fs::write(fixture.root.join(name), text).unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
            app.bind_keys(crate::actions::key_bindings(app));
            crate::project_switch::install(
                fixture.temp.path().join("recent"),
                &fixture.root,
                |_| {},
                app,
            );
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.lsp_environment = fixture.environment.clone();
            view.open_project(fixture.root.clone(), cx);
            view.begin_folder_trust(fixture.temp.path().join("trust"), cx);
            view.open_document(fixture.root.join(name), cx);
            view.focus_editor(window, cx);
            view
        });
        let mut h = Self {
            fixture,
            owner: window.root(cx).unwrap(),
            visual: VisualTestContext::from_window(window.into(), cx),
        };
        h.answer(json!([]));
        h.until(|h| {
            h.read(|view| {
                view.trust_dialog_visible()
                    && view
                        .documents
                        .active()
                        .is_some_and(|doc| doc.buffer.is_some())
            })
        });
        if trust {
            h.owner
                .update(&mut h.visual, |view, cx| view.answer_folder_trust(true, cx));
        }
        h
    }

    fn capable(cx: &mut TestAppContext, text: &str) -> Self {
        Self::new(cx, text, "a.ts", true, true)
    }

    fn read<T>(&self, f: impl FnOnce(&Foundation) -> T) -> T {
        self.owner.read_with(&self.visual, |view, _| f(view))
    }

    fn draw(&mut self) {
        self.visual.update(|window, app| {
            window.refresh();
            window.draw(app).clear(app);
        });
        self.visual.run_until_parked();
    }

    #[track_caller]
    fn until(&mut self, ready: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            self.draw();
            if ready(self) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "inlay wait timed out (ready {}, requests {}, settled {})",
                self.read(Foundation::language_server_ready),
                self.messages(HINT).len(),
                self.read(Foundation::inlay_hints_settled)
            );
            std::thread::yield_now();
        }
    }

    fn advance(&mut self, ms: u64) {
        self.visual
            .executor()
            .advance_clock(Duration::from_millis(ms));
        self.draw();
    }

    fn answer(&self, value: Value) {
        fs::write(
            self.fixture.log.with_extension("jsonl.answer"),
            value.to_string(),
        )
        .unwrap();
    }

    fn hint(&self, line: usize, character: usize, label: &str) {
        self.answer(
            json!([{"position":{"line":line,"character":character},"kind":2,"label":label}]),
        );
    }

    fn mode(&self, mode: &str) {
        fs::write(self.fixture.log.with_extension("jsonl.mode"), mode).unwrap();
    }

    fn messages(&self, method: &str) -> Vec<Value> {
        self.fixture
            .messages()
            .into_iter()
            .filter(|m| m["method"] == method)
            .collect()
    }

    fn wait_for_requests(&mut self, count: usize) {
        self.until(|h| h.messages(HINT).len() >= count);
        assert_eq!(self.messages(HINT).len(), count);
    }

    fn settled(&mut self, count: usize) {
        self.wait_for_requests(count);
        self.until(|h| h.read(Foundation::inlay_hints_settled));
    }

    fn hints(&self) -> Vec<(usize, String)> {
        self.read(|view| {
            view.documents
                .active()
                .unwrap()
                .inlay_hints
                .snapshot()
                .on_row(0..=usize::MAX)
                .iter()
                .map(|hint| (hint.byte, hint.label.to_string()))
                .collect()
        })
    }

    fn visible(&self) -> std::ops::Range<usize> {
        self.read(|view| {
            view.documents
                .active()
                .unwrap()
                .viewport
                .borrow()
                .visible
                .clone()
        })
    }

    fn scroll(&mut self, line: usize) {
        self.visual.update(|_, app| {
            let height = app.global::<ThemeAdapter>().scales.typography.code_md.line;
            self.owner.update(app, |view, cx| {
                let doc = view.documents.active().unwrap();
                let mut viewport = doc.viewport.borrow_mut();
                viewport.scroll_to(0., line as f32 * height);
                cx.notify();
            });
        });
        self.draw();
    }

    fn insert(&mut self, text: &str) {
        self.owner.update(&mut self.visual, |view, cx| {
            view.edit(EditCommand::Insert(text), EditKind::Isolated, cx)
        });
        self.draw();
    }

    fn compose(&mut self, text: &str) {
        self.visual.update(|window, app| {
            self.owner.update(app, |view, cx| {
                view.replace_and_mark_text_in_range(None, text, None, window, cx)
            });
        });
        self.draw();
    }

    fn release(&mut self) {
        let saves = self.messages(SAVE).len();
        self.owner.update(&mut self.visual, |view, _| {
            let key = view.documents.active().unwrap().key().unwrap();
            view.lsp_session
                .as_ref()
                .unwrap()
                .send(Command::Save(key.clone()));
        });
        self.until(|h| h.messages(SAVE).len() == saves + 1);
    }

    fn open(&mut self, name: &str, text: &str) {
        let path = self.fixture.root.join(name);
        fs::write(&path, text).unwrap();
        self.owner
            .update(&mut self.visual, |view, cx| view.open_document(path, cx));
        self.until(|h| {
            h.read(|view| {
                view.documents
                    .active()
                    .is_some_and(|doc| doc.path.ends_with(name) && doc.buffer.is_some())
            })
        });
    }

    fn retarget(&mut self, name: &str) {
        let (id, version, old) = self.read(|view| {
            let doc = view.documents.active().unwrap();
            (doc.id, doc.version, doc.path.clone())
        });
        let path = self.fixture.root.join(name);
        fs::rename(old, &path).unwrap();
        let disk = tempest_project::open_file(path).unwrap().disk;
        self.owner.update(&mut self.visual, |view, cx| {
            view.documents.retarget(id, disk).unwrap();
            assert_eq!(view.documents.active, Some(id));
            assert_eq!(view.documents.get(id).unwrap().version, version);
            cx.notify();
        });
        self.draw();
    }

    fn shutdown(&mut self) {
        if let Some(session) = self.owner.update(&mut self.visual, |view, _| {
            view.take_language_server_for_shutdown()
        }) {
            runtime().block_on(session.shutdown());
        }
        self.draw();
    }
}

#[gpui::test]
fn no_request_without_a_ready_server(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "call(20)", "a.ts", true, false);
    h.advance(1000);
    assert!(h.messages(HINT).is_empty());
    assert!(h.hints().is_empty());
    assert!(h.read(Foundation::inlay_hints_settled));
}

#[gpui::test]
fn json_and_plain_text_do_not_request_hints_from_a_ready_server(cx: &mut TestAppContext) {
    let mut h = Harness::capable(cx, "call(20)");
    h.settled(1);
    for (name, text) in [("config.json", "{}"), ("plain.txt", "plain")] {
        h.open(name, text);
        h.advance(1000);
        assert_eq!(h.messages(HINT).len(), 1);
        assert!(h.hints().is_empty());
    }
    h.shutdown();
}

#[gpui::test]
fn an_unsupported_server_gets_only_handshake_configuration(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "call(20)", "a.ts", false, true);
    h.until(|h| {
        h.read(Foundation::language_server_ready) && h.messages("textDocument/didOpen").len() == 1
    });
    h.advance(1000);
    h.release();
    assert_eq!(h.messages(CONFIGURE).len(), 1);
    assert!(h.messages(HINT).is_empty());
    h.shutdown();
}

#[gpui::test]
fn all_off_preferences_need_only_the_handshake_configuration(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "call(20)", "a.ts", true, false);
    h.owner.update(&mut h.visual, |view, cx| {
        view.settings.inlay_parameter_names = false;
        view.settings.inlay_variable_types = false;
        view.settings.inlay_return_types = false;
        view.settings.inlay_enum_values = false;
        view.answer_folder_trust(true, cx);
    });
    h.until(|h| {
        h.read(Foundation::language_server_ready) && h.messages("textDocument/didOpen").len() == 1
    });
    h.advance(1000);
    h.release();
    assert_eq!(h.messages(CONFIGURE).len(), 1);
    assert!(h.messages(HINT).is_empty());
    h.shutdown();
}

#[gpui::test]
fn open_requests_the_visible_rows_and_one_viewport_of_margin(cx: &mut TestAppContext) {
    let mut h = Harness::capable(cx, &"call(20)\n".repeat(400));
    h.settled(1);
    let visible = h.visible();
    assert_eq!(visible.start, 0);
    assert!(visible.len() > 1 && visible.end < 200);
    assert_eq!(
        h.messages(HINT)[0]["params"]["range"],
        json!({
            "start":{"line":0,"character":0},
            "end":{"line":visible.len()*2,"character":0}
        })
    );
    h.shutdown();
}

#[gpui::test]
fn typing_waits_250_ms_after_the_last_edit(cx: &mut TestAppContext) {
    let mut h = Harness::capable(cx, "call(20)");
    h.settled(1);
    for key in ["a", "b", "c"] {
        h.insert(key);
        h.advance(100);
        h.release();
        assert_eq!(
            h.messages(HINT).len(),
            1,
            "a keystroke sent a request early"
        );
        assert!(!h.read(Foundation::inlay_hints_settled));
    }
    h.advance(149);
    h.release();
    assert_eq!(h.messages(HINT).len(), 1);
    h.advance(1);
    h.settled(2);
    h.advance(1000);
    h.release();
    assert_eq!(h.messages(HINT).len(), 2);
    h.shutdown();
}

#[gpui::test]
fn scroll_inside_coverage_is_free_and_outside_waits_100_ms(cx: &mut TestAppContext) {
    let mut h = Harness::capable(cx, &"call(20)\n".repeat(400));
    h.settled(1);
    let height = h.visible().len();
    h.scroll(2);
    h.advance(100);
    h.release();
    assert_eq!(h.messages(HINT).len(), 1);
    h.scroll(height * 4);
    let visible = h.visible();
    assert!(visible.start >= height * 3);
    h.advance(99);
    h.release();
    assert_eq!(h.messages(HINT).len(), 1);
    h.advance(1);
    h.settled(2);
    let range = &h.messages(HINT)[1]["params"]["range"];
    assert_eq!(range["start"]["line"], visible.start - visible.len());
    assert_eq!(range["end"]["line"], visible.end + visible.len());
    h.shutdown();
}

#[gpui::test]
fn an_earlier_scroll_reply_preserves_hints_on_the_returned_viewport(cx: &mut TestAppContext) {
    let mut h = Harness::capable(cx, &"call(20)\n".repeat(400));
    h.hint(0, 5, "top:");
    h.settled(1);
    assert_eq!(h.hints(), [(5, "top:".into())]);
    let distant = h.visible().len() * 4;
    h.mode("timeout");
    h.hint(distant, 5, "distant:");
    h.scroll(distant);
    h.advance(100);
    h.wait_for_requests(2);
    h.scroll(0);
    assert_eq!(h.visible().start, 0);
    h.release();
    let distant_hint = (distant * "call(20)\n".len() + 5, "distant:".into());
    h.until(|h| h.hints().contains(&distant_hint));
    assert_eq!(h.messages(HINT).len(), 2);
    assert_eq!(h.hints(), [(5, "top:".into()), distant_hint]);
    h.shutdown();
}

#[gpui::test]
fn a_three_thousand_line_fold_is_skipped_by_the_wire_requests(cx: &mut TestAppContext) {
    let mut h = Harness::new(
        cx,
        &format!("header\n{}call(20)\n", "hidden\n".repeat(3000)),
        "a.ts",
        true,
        false,
    );
    h.hint(3001, 5, "timeout:");
    h.owner.update(&mut h.visual, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let end = buffer.line_to_byte(3001) - 1;
        assert!(doc.folds.insert(
            buffer,
            Fold {
                start: 6,
                end,
                closer: None
            }
        ));
        view.answer_folder_trust(true, cx);
    });
    h.settled(2);
    let mut ranges: Vec<_> = h
        .messages(HINT)
        .into_iter()
        .map(|m| m["params"]["range"].clone())
        .collect();
    ranges.sort_by_key(|r| r["start"]["line"].as_u64().unwrap());
    assert_eq!(
        ranges,
        [
            json!({"start":{"line":0,"character":0},"end":{"line":1,"character":0}}),
            json!({"start":{"line":3001,"character":0},"end":{"line":3002,"character":0}}),
        ]
    );
    assert_eq!(h.hints(), [(7 + 3000 * 7 + 5, "timeout:".into())]);
    h.owner.update(&mut h.visual, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        assert!(doc.folds.remove(0));
        cx.notify();
    });
    h.draw();
    h.advance(100);
    h.settled(3);
    let unfolded = &h.messages(HINT)[2]["params"]["range"];
    assert_eq!(unfolded["start"], json!({"line":0,"character":0}));
    assert!((2..3001).contains(&unfolded["end"]["line"].as_u64().unwrap()));
    // The answer covers only the unfolded rows, so the hint below them stays.
    assert_eq!(h.hints(), [(7 + 3000 * 7 + 5, "timeout:".into())]);
    h.shutdown();
}

#[gpui::test]
fn a_new_request_cancels_the_previous_wire_id(cx: &mut TestAppContext) {
    let mut h = Harness::capable(cx, "call(20)");
    h.mode("timeout");
    h.hint(0, 5, "obsolete");
    h.wait_for_requests(1);
    let old_id = h.messages(HINT)[0]["id"].clone();
    h.mode("normal");
    h.hint(0, 6, "current");
    h.insert("a");
    h.advance(250);
    h.settled(2);
    h.until(|h| {
        h.messages("$/cancelRequest")
            .iter()
            .any(|m| m["params"]["id"] == old_id)
    });
    h.release();
    assert_eq!(h.hints(), [(6, "current".into())]);
    h.shutdown();
}

#[gpui::test]
fn an_old_version_answer_cannot_replace_shifted_hints(cx: &mut TestAppContext) {
    let mut h = Harness::capable(cx, "call(20)");
    h.hint(0, 5, "original");
    h.settled(1);
    h.mode("timeout");
    h.hint(0, 5, "obsolete");
    h.insert("a");
    h.advance(250);
    h.wait_for_requests(2);
    h.insert("b");
    assert_eq!(h.hints(), [(7, "original".into())]);
    h.release();
    assert_eq!(h.hints(), [(7, "original".into())]);
    h.mode("normal");
    h.hint(0, 7, "current");
    h.advance(250);
    h.settled(3);
    assert_eq!(h.hints(), [(7, "current".into())]);
    h.shutdown();
}

#[gpui::test]
fn restart_keeps_shifted_hints_until_the_new_generation_answers(cx: &mut TestAppContext) {
    let mut h = Harness::capable(cx, "call(20)");
    h.hint(0, 5, "original");
    h.settled(1);
    h.mode("timeout");
    h.hint(0, 6, "obsolete");
    h.insert("a");
    h.advance(250);
    h.wait_for_requests(2);
    h.owner.update(&mut h.visual, |view, cx| {
        assert!(view.restart_language_server(cx))
    });
    h.wait_for_requests(3);
    assert_eq!(h.hints(), [(6, "original".into())]);
    h.insert("b");
    h.mode("normal");
    h.hint(0, 7, "new server");
    h.advance(250);
    h.settled(4);
    assert_eq!(h.hints(), [(7, "new server".into())]);
    h.shutdown();
    assert!(h.hints().is_empty());
}

#[gpui::test]
fn composition_discards_an_answer_and_commit_requests_once(cx: &mut TestAppContext) {
    let mut h = Harness::capable(cx, "call(20)");
    h.hint(0, 5, "original");
    h.settled(1);
    h.mode("timeout");
    h.hint(0, 6, "obsolete");
    h.insert("a");
    h.advance(250);
    h.wait_for_requests(2);
    h.compose("tiế");
    h.release();
    h.until(|h| h.read(Foundation::inlay_hints_settled));
    h.advance(1000);
    assert_eq!(h.messages(HINT).len(), 2);
    assert_eq!(h.hints(), [(6, "original".into())]);
    h.mode("normal");
    h.hint(0, 9, "committed");
    h.visual.simulate_input("tiế");
    h.draw();
    h.advance(250);
    h.settled(3);
    assert_eq!(h.hints(), [(6 + "tiế".len(), "committed".into())]);
    h.advance(1000);
    h.release();
    assert_eq!(h.messages(HINT).len(), 3);
    h.shutdown();
}

#[gpui::test]
fn a_pending_timer_sends_nothing_while_composing(cx: &mut TestAppContext) {
    let mut h = Harness::capable(cx, "call(20)");
    h.settled(1);
    h.insert("a");
    h.compose("tiế");
    h.advance(250);
    h.release();
    assert_eq!(h.messages(HINT).len(), 1);
    h.visual.simulate_input("tiế");
    h.draw();
    h.advance(250);
    h.settled(2);
    h.shutdown();
}

#[gpui::test]
fn retargeting_clears_inlay_coverage_and_requests_the_new_uri(cx: &mut TestAppContext) {
    let mut h = Harness::capable(cx, "call(20)");
    h.hint(0, 5, "old:");
    h.settled(1);
    assert_eq!(h.hints(), [(5, "old:".into())]);
    h.mode("timeout");
    h.hint(0, 5, "new:");
    h.retarget("b.ts");
    assert!(h.hints().is_empty(), "old URI hints survived retargeting");
    assert!(h.read(|view| {
        view.documents
            .active()
            .unwrap()
            .inlay_hints
            .covered()
            .is_none()
    }));
    h.wait_for_requests(2);
    let uri = h.read(|view| {
        tempest_lsp::sync::key_to_uri(view.documents.active().unwrap().key().unwrap()).unwrap()
    });
    assert_eq!(h.messages(HINT)[1]["params"]["textDocument"]["uri"], uri);
    h.release();
    h.settled(2);
    assert_eq!(h.hints(), [(5, "new:".into())]);
    h.shutdown();
}

#[gpui::test]
fn retargeting_to_plain_text_clears_the_painted_hints(cx: &mut TestAppContext) {
    let mut h = Harness::capable(cx, "call(20)");
    h.hint(0, 5, "old:");
    h.settled(1);
    assert_eq!(h.hints(), [(5, "old:".into())]);
    h.retarget("a.txt");
    assert!(h.read(|view| {
        let doc = view.documents.active().unwrap();
        doc.viewport.borrow().inlays.is_empty() && doc.inlay_hints.covered().is_none()
    }));
    assert!(h.hints().is_empty());
    h.advance(1_000);
    assert_eq!(h.messages(HINT).len(), 1);
    h.shutdown();
}

#[gpui::test]
fn each_tab_keeps_its_answer(cx: &mut TestAppContext) {
    let mut h = Harness::capable(cx, "call(20)");
    h.hint(0, 5, "first");
    h.settled(1);
    let first = h.read(|view| view.documents.active.unwrap());
    h.hint(0, 5, "second");
    h.open("b.ts", "call(40)");
    h.settled(2);
    assert_eq!(h.hints(), [(5, "second".into())]);
    h.visual.update(|window, app| {
        h.owner
            .update(app, |view, cx| view.switch_document(first, window, cx));
    });
    h.advance(250);
    h.release();
    assert_eq!(h.messages(HINT).len(), 2);
    assert_eq!(h.hints(), [(5, "first".into())]);
    h.shutdown();
}

#[gpui::test]
fn an_unanswered_request_does_not_block_an_edit(cx: &mut TestAppContext) {
    let mut h = Harness::capable(cx, "call(20)");
    h.mode("timeout");
    h.wait_for_requests(1);
    h.insert("a");
    assert!(!h.read(Foundation::inlay_hints_settled));
    assert_eq!(
        h.read(|view| view
            .documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .serialize()),
        "acall(20)"
    );
    h.shutdown();
}

#[gpui::test]
fn a_ready_connection_gets_one_default_configuration_per_generation(cx: &mut TestAppContext) {
    let mut h = Harness::capable(cx, "call(20)");
    h.settled(1);
    fs::write(
        h.fixture.log.with_extension("jsonl.exit-on"),
        json!({"method": HINT, "count":1}).to_string(),
    )
    .unwrap();
    h.insert("a");
    h.advance(250);
    h.settled(3);
    assert_eq!(
        h.read(|view| view.lsp_status.connection.as_ref().unwrap().generation),
        2
    );
    h.release();
    let configurations = h.messages(CONFIGURE);
    assert_eq!(configurations.len(), 4);
    for generation in configurations.chunks_exact(2) {
        let handshake = &generation[0]["params"]["settings"];
        let ready = &generation[1]["params"]["settings"];
        assert_eq!(
            handshake["typescript"]["inlayHints"]["includeInlayParameterNameHints"],
            "none"
        );
        assert_eq!(ready["completions"]["completeFunctionCalls"], true);
        assert_eq!(ready["typescript"], ready["javascript"]);
        assert_eq!(
            ready["typescript"]["inlayHints"],
            json!({
                "includeInlayParameterNameHints":"literals",
                "includeInlayParameterNameHintsWhenArgumentMatchesName":false,
                "includeInlayFunctionParameterTypeHints":false,
                "includeInlayVariableTypeHints":false,
                "includeInlayVariableTypeHintsWhenTypeMatchesName":false,
                "includeInlayPropertyDeclarationTypeHints":false,
                "includeInlayFunctionLikeReturnTypeHints":true,
                "includeInlayEnumMemberValueHints":true
            })
        );
    }
    h.shutdown();
}

#[gpui::test]
fn switching_projects_drops_the_timer_and_request(cx: &mut TestAppContext) {
    let mut h = Harness::capable(cx, "call(20)");
    h.mode("timeout");
    h.wait_for_requests(1);
    h.insert("a");
    h.owner.update(&mut h.visual, |view, cx| {
        let id = view.documents.active.unwrap();
        view.documents.get_mut(id).unwrap().dirty = false;
        cx.notify();
    });
    let next = h.fixture.temp.path().join("next");
    fs::create_dir(&next).unwrap();
    h.visual.update(|window, app| {
        h.owner.update(app, |view, cx| {
            view.request_project_switch(next, window, cx)
        });
    });
    h.until(|h| h.messages("exit").len() == 1);
    h.advance(1000);
    assert!(h.read(Foundation::inlay_hints_settled));
    assert_eq!(h.messages(HINT).len(), 1);
}

#[gpui::test]
fn a_refresh_with_unchanged_hints_reshapes_no_row(cx: &mut TestAppContext) {
    let mut h = Harness::capable(cx, "call(20)\nother(30)");
    h.hint(0, 5, "timeout:");
    h.settled(1);
    h.insert(" ");
    h.hint(0, 6, "timeout:");
    let geometry = |h: &mut Harness| {
        h.visual.update(|window, app| {
            let a = app.global::<ThemeAdapter>();
            let ink = color(a.theme.color.editor_inlay_hint_background);
            let height = a.scales.typography.code_sm.line * window.scale_factor();
            let pills: Vec<_> = window
                .painted_quads()
                .into_iter()
                .filter(|quad| {
                    quad.background == ink.into()
                        && quad.bounds.size.height == height.into()
                        && quad.corner_radii.top_left == (height / 2.).into()
                })
                .map(|q| q.bounds)
                .collect();
            assert_eq!(pills.len(), 1);
            let view = h.owner.read(app);
            let width = view
                .documents
                .active()
                .unwrap()
                .viewport
                .borrow()
                .content_width;
            let bounds = view.input.bounds.unwrap().1;
            let positions = [7, 12].map(|byte| {
                view.input_range_bounds(byte..byte, bounds, window, app)
                    .unwrap()
            });
            (pills, width, positions)
        })
    };
    let before = geometry(&mut h);
    h.advance(250);
    h.settled(2);
    assert_eq!(geometry(&mut h), before);
    h.shutdown();
}

impl Harness {
    fn apply_inlay_settings(&mut self, change: impl FnOnce(&mut Settings)) {
        self.owner.update(&mut self.visual, |view, cx| {
            let mut settings = view.settings.clone();
            change(&mut settings);
            view.apply_settings(Ok(settings), cx);
        });
        self.draw();
    }

    fn last_configuration(&self, count: usize) -> Value {
        let configurations = self.messages(CONFIGURE);
        assert_eq!(configurations.len(), count);
        let settings = &configurations[count - 1]["params"]["settings"];
        assert_eq!(settings["completions"]["completeFunctionCalls"], true);
        assert_eq!(settings["typescript"], settings["javascript"]);
        settings["typescript"]["inlayHints"].clone()
    }

    fn toggle(&mut self) {
        self.visual
            .dispatch_action(crate::actions::ToggleInlayHints);
        self.draw();
    }

    fn refresh_event(&mut self, current: bool) {
        self.owner.update(&mut self.visual, |view, cx| {
            let server = view.lsp_status.server.unwrap();
            let generation = view.lsp_status.connection.as_ref().unwrap().generation;
            let generation = if current { generation } else { generation - 1 };
            view.receive_language_event(
                view.lsp_epoch,
                Event::InlayHintRefresh { server, generation },
                cx,
            );
        });
        self.draw();
    }
}

#[gpui::test]
fn changing_each_kind_configures_only_that_flag_and_refetches(cx: &mut TestAppContext) {
    let mut h = Harness::capable(cx, "call(20)");
    h.settled(1);
    let mut expected = h.last_configuration(2);
    let kinds: [(&str, Value, fn(&mut Settings)); 4] = [
        ("includeInlayParameterNameHints", json!("none"), |s| {
            s.inlay_parameter_names = false;
        }),
        ("includeInlayVariableTypeHints", json!(true), |s| {
            s.inlay_variable_types = true;
        }),
        (
            "includeInlayFunctionLikeReturnTypeHints",
            json!(false),
            |s| {
                s.inlay_return_types = false;
            },
        ),
        ("includeInlayEnumMemberValueHints", json!(false), |s| {
            s.inlay_enum_values = false;
        }),
    ];
    for (i, (flag, value, change)) in kinds.into_iter().enumerate() {
        h.hint(0, 5, flag);
        h.apply_inlay_settings(change);
        h.release();
        expected[flag] = value;
        assert_eq!(h.last_configuration(i + 3), expected);
        h.settled(i + 2);
        assert_eq!(h.hints(), [(5, flag.into())]);
        let messages = h.fixture.messages();
        let configuration = messages.iter().rposition(|m| m["method"] == CONFIGURE);
        let request = messages.iter().rposition(|m| m["method"] == HINT);
        assert!(configuration.unwrap() < request.unwrap());
    }
    h.advance(1000);
    h.release();
    assert_eq!(h.last_configuration(6), expected);
    assert_eq!(h.messages(HINT).len(), 5);
    h.shutdown();
}

#[gpui::test]
fn disabling_the_master_setting_clears_hints_and_cancels_requests(cx: &mut TestAppContext) {
    let mut h = Harness::capable(cx, "call(20)");
    h.hint(0, 5, "timeout:");
    h.settled(1);
    let off = h.messages(CONFIGURE)[0]["params"]["settings"]["typescript"]["inlayHints"].clone();
    h.mode("timeout");
    h.insert(" ");
    h.advance(250);
    h.wait_for_requests(2);
    let held = h.messages(HINT)[1]["id"].clone();
    h.apply_inlay_settings(|s| s.inlay_enabled = false);
    h.until(|h| h.messages(CONFIGURE).len() == 3);
    assert_eq!(h.last_configuration(3), off);
    assert!(h.hints().is_empty());
    assert!(h.read(Foundation::inlay_hints_settled));
    h.until(|h| {
        h.messages("$/cancelRequest")
            .iter()
            .any(|m| m["params"]["id"] == held)
    });
    h.release();
    h.advance(1000);
    assert_eq!(h.messages(HINT).len(), 2);
    assert!(h.hints().is_empty());
    h.mode("normal");
    h.hint(0, 6, "restored:");
    h.apply_inlay_settings(|s| s.inlay_enabled = true);
    h.settled(3);
    assert_eq!(h.hints(), [(6, "restored:".into())]);
    h.shutdown();
}

#[gpui::test]
fn turning_off_the_last_kind_clears_without_requesting(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, "call(20)", "a.ts", true, false);
    h.hint(0, 5, "timeout:");
    h.apply_inlay_settings(|s| {
        s.inlay_return_types = false;
        s.inlay_enum_values = false;
    });
    h.owner
        .update(&mut h.visual, |view, cx| view.answer_folder_trust(true, cx));
    h.settled(1);
    let off = h.messages(CONFIGURE)[0]["params"]["settings"]["typescript"]["inlayHints"].clone();
    h.apply_inlay_settings(|s| s.inlay_parameter_names = false);
    assert!(h.hints().is_empty());
    h.advance(1000);
    h.release();
    assert_eq!(h.last_configuration(3), off);
    assert_eq!(h.messages(HINT).len(), 1);
    h.shutdown();
}

#[gpui::test]
fn toggle_hides_then_restores_hints_without_writing_settings(cx: &mut TestAppContext) {
    let mut h = Harness::capable(cx, "call(20)");
    let config = h.fixture.temp.path().join("settings.json");
    let settings = b"{\"editor.inlayHints.enabled\":true}\n";
    fs::write(&config, settings).unwrap();
    h.owner.update(&mut h.visual, |view, _| {
        view.config_directory = config.parent().map(ToOwned::to_owned);
    });
    h.hint(0, 5, "timeout:");
    h.settled(1);
    let enabled = h.last_configuration(2);
    h.toggle();
    assert!(h.hints().is_empty());
    h.advance(1000);
    h.release();
    assert_eq!(h.messages(HINT).len(), 1);
    assert_eq!(
        h.last_configuration(3)["includeInlayParameterNameHints"],
        "none"
    );
    assert!(h.read(|view| view.settings.inlay_enabled));
    assert_eq!(fs::read(&config).unwrap(), settings);
    h.toggle();
    h.settled(2);
    assert_eq!(h.last_configuration(4), enabled);
    assert_eq!(h.hints(), [(5, "timeout:".into())]);
    assert_eq!(fs::read(&config).unwrap(), settings);
    h.shutdown();
}

#[gpui::test]
fn a_new_foundation_starts_with_hints_on_after_a_toggle(cx: &mut TestAppContext) {
    let mut first = Harness::capable(cx, "call(20)");
    first.settled(1);
    first.toggle();
    first.shutdown();
    let mut next = Harness::capable(cx, "call(20)");
    next.hint(0, 5, "timeout:");
    next.settled(1);
    assert_eq!(next.hints(), [(5, "timeout:".into())]);
    next.shutdown();
}

#[gpui::test]
fn a_server_refresh_refetches_immediately_and_keeps_hints_until_the_answer(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::capable(cx, "call(20)");
    h.hint(0, 5, "old:");
    h.settled(1);
    h.mode("timeout");
    h.hint(0, 5, "new:");
    fs::write(h.fixture.log.with_extension("jsonl.refresh"), "").unwrap();
    h.release();
    h.wait_for_requests(2);
    assert_eq!(h.hints(), [(5, "old:".into())]);
    h.release();
    h.settled(2);
    assert_eq!(h.hints(), [(5, "new:".into())]);
    h.shutdown();
}

#[gpui::test]
fn a_refresh_from_an_old_generation_is_ignored(cx: &mut TestAppContext) {
    let mut h = Harness::capable(cx, "call(20)");
    h.hint(0, 5, "old:");
    h.settled(1);
    h.hint(0, 5, "unexpected:");
    h.refresh_event(false);
    h.advance(1000);
    h.release();
    assert_eq!(h.messages(HINT).len(), 1);
    assert_eq!(h.hints(), [(5, "old:".into())]);
    h.shutdown();
}

#[gpui::test]
fn a_server_refresh_uses_the_pending_edit_deadline(cx: &mut TestAppContext) {
    let mut h = Harness::capable(cx, "call(20)");
    h.hint(0, 5, "old:");
    h.settled(1);
    h.insert(" ");
    h.hint(0, 6, "new:");
    h.advance(100);
    h.refresh_event(true);
    h.advance(149);
    h.release();
    assert_eq!(h.messages(HINT).len(), 1);
    assert_eq!(h.hints(), [(6, "old:".into())]);
    h.advance(1);
    h.settled(2);
    assert_eq!(h.hints(), [(6, "new:".into())]);
    h.shutdown();
}

#[gpui::test]
fn a_failed_request_retries_the_same_viewport_with_backoff(cx: &mut TestAppContext) {
    let mut h = Harness::capable(cx, "call(20)");
    h.mode("error");
    h.wait_for_requests(1);
    h.until(|h| h.read(|view| !view.inlay_request_in_flight()));
    assert!(h.hints().is_empty());
    assert_eq!(h.messages(HINT).len(), 1);
    h.advance(100);
    assert_eq!(h.messages(HINT).len(), 1);
    h.advance(1_000);
    h.wait_for_requests(2);
    h.until(|h| h.read(|view| !view.inlay_request_in_flight()));
    assert_eq!(h.messages(HINT).len(), 2);
    h.mode("normal");
    h.hint(0, 5, "recovered:");
    h.advance(1_000);
    assert_eq!(h.messages(HINT).len(), 2);
    h.advance(1_000);
    h.settled(3);
    let requests = h.messages(HINT);
    assert_eq!(requests[0]["params"], requests[1]["params"]);
    assert_eq!(requests[1]["params"], requests[2]["params"]);
    assert_eq!(h.hints(), [(5, "recovered:".into())]);
    h.shutdown();
}

#[gpui::test]
fn a_partial_folded_reply_retries_every_run_without_publishing_partial_hints(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx, "call(20)\nhidden\ncall(30)", "a.ts", true, false);
    h.mode("error-later-run");
    h.answer(json!([
        {"position":{"line":0,"character":4},"kind":2,"label":"first:"},
        {"position":{"line":2,"character":5},"kind":2,"label":"last:"}
    ]));
    h.owner.update(&mut h.visual, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        assert!(doc.folds.insert(
            buffer,
            Fold {
                start: 8,
                end: buffer.line_to_byte(2) - 1,
                closer: None
            },
        ));
        view.answer_folder_trust(true, cx);
    });
    h.wait_for_requests(2);
    h.until(|h| h.read(|view| !view.inlay_request_in_flight()));
    assert!(h.hints().is_empty());
    h.mode("normal");
    h.advance(1_000);
    h.settled(4);
    let requests = h.messages(HINT);
    assert_eq!(requests[0]["params"], requests[2]["params"]);
    assert_eq!(requests[1]["params"], requests[3]["params"]);
    assert_eq!(h.hints(), [(4, "first:".into()), (21, "last:".into())]);
    h.shutdown();
}

#[gpui::test]
fn turning_a_kind_off_removes_its_hints_outside_the_refetched_window(cx: &mut TestAppContext) {
    let mut h = Harness::capable(cx, &"call(20)\n".repeat(400));
    h.hint(0, 5, "top:");
    h.settled(1);
    let distant = h.visible().len() * 4;
    h.hint(distant, 5, "distant:");
    h.scroll(distant);
    h.advance(100);
    h.settled(2);
    let distant_hint = (distant * "call(20)\n".len() + 5, "distant:".into());
    assert_eq!(h.hints(), [(5, "top:".into()), distant_hint]);
    h.answer(json!([]));
    h.apply_inlay_settings(|s| s.inlay_parameter_names = false);
    assert!(h.hints().is_empty());
    h.settled(3);
    h.scroll(0);
    assert_eq!(h.visible().start, 0);
    assert!(h.hints().is_empty());
    h.shutdown();
}
