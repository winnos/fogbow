use crate::{
    foundation::Foundation,
    state::{
        folds::Fold,
        lsp::{
            Command,
            tests::{Fixture, runtime},
        },
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{Entity, TestAppContext, VisualTestContext};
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
        else:
            send(dict(id=message['id'], result=result))
    if method == 'textDocument/didSave':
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
    assert!(h.hints().is_empty());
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
