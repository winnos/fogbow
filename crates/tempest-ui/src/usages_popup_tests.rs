use crate::{
    foundation::Foundation,
    state::{
        find_usages::PopupRow,
        lsp::{
            Event,
            tests::{ReferencePeer, runtime},
        },
    },
    usages_popup::Session,
};
use gpui::{Context, Entity, EntityInputHandler, TestAppContext, VisualTestContext, Window};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tempest_lsp::lifecycle::{ServerId, State};
use tempest_text::Buffer;

const OPEN: &str = "cmd-alt-f7";
const SOURCE: &str = "let count = 0;\ncount++;\n";

struct Workbench {
    temp: tempfile::TempDir,
    owner: Entity<Foundation>,
    visual: VisualTestContext,
    peer: ReferencePeer,
}

impl Workbench {
    fn open(cx: &mut TestAppContext, source: &str) -> Self {
        cx.executor().allow_parking();
        let (temp, owner, visual) = crate::input::tests::setup(cx, source.as_bytes());
        let (peer, session) = ReferencePeer::start(Buffer::new(source));
        let root = temp.path().canonicalize().unwrap();
        let mut work = Self {
            temp,
            owner,
            visual,
            peer,
        };
        work.until(|w| w.read(|v| v.documents.active().is_some()));
        work.update(|view, window, cx| {
            view.canonical_file_operation_root = Some(root);
            view.lsp_session = Some(session);
            let doc = view.documents.active().unwrap();
            view.lsp_attached.insert(doc.id, doc.key().unwrap().clone());
            view.select_at(4, false, false, cx);
            window.activate_window();
        });
        work.ready();
        work
    }

    fn ready(&mut self) {
        let connection = self.peer.connection.clone();
        self.update(|view, _, cx| {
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
        self.visual.run_until_parked();
    }

    fn update<R>(
        &mut self,
        f: impl FnOnce(&mut Foundation, &mut Window, &mut Context<Foundation>) -> R,
    ) -> R {
        self.visual
            .update(|window, cx| self.owner.update(cx, |view, cx| f(view, window, cx)))
    }

    fn read<R>(&self, f: impl FnOnce(&Foundation) -> R) -> R {
        self.owner.read_with(&self.visual, |view, _| f(view))
    }

    fn popup<R>(&self, f: impl FnOnce(&Session) -> R) -> R {
        self.read(|view| f(view.popup.as_ref().unwrap().usages.as_ref().unwrap()))
    }

    #[track_caller]
    fn until(&mut self, mut ready: impl FnMut(&mut Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            self.visual
                .executor()
                .advance_clock(Duration::from_millis(32));
            self.visual.run_until_parked();
            if ready(self) {
                return;
            }
            assert!(Instant::now() < deadline, "usages popup did not settle");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn keys(&mut self, keys: &str) {
        self.visual.simulate_keystrokes(keys);
        self.visual.run_until_parked();
    }

    fn message(&mut self, method: &str) -> Value {
        let mut found = None;
        self.until(|work| {
            found = work
                .peer
                .messages
                .try_iter()
                .find(|message| message["method"] == method);
            found.is_some()
        });
        found.unwrap()
    }

    fn answer(&mut self, locations: Value) {
        let request = self.message("textDocument/references");
        assert_eq!(request["params"]["context"]["includeDeclaration"], false);
        self.peer
            .replies
            .send(json!({"jsonrpc":"2.0","id":request["id"],"result":locations}))
            .unwrap();
        self.until(|w| w.popup(|p| p.model.status.message() != Some("Finding usages…")));
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.temp.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    fn origin(&self) -> PathBuf {
        self.temp.path().join("a.ts")
    }

    fn hits(&self, path: &Path, count: usize) -> Value {
        json!(
            (0..count)
                .map(|line| location(path, line, 0))
                .collect::<Vec<_>>()
        )
    }
}

impl Drop for Workbench {
    fn drop(&mut self) {
        if let Some(session) = self.update(|v, _, _| v.take_language_server_for_shutdown()) {
            runtime().block_on(session.shutdown());
        }
    }
}

fn location(path: &Path, line: usize, character: usize) -> Value {
    json!({"uri":tempest_lsp::sync::path_to_uri(path).unwrap(), "range":{
        "start":{"line":line,"character":character}, "end":{"line":line,"character":character+5}
    }})
}

#[gpui::test]
fn cmd_alt_f7_opens_the_popup_at_the_caret_with_file_and_line(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, SOURCE);
    work.keys(OPEN);
    work.answer(json!([location(&work.origin(), 1, 0)]));
    let panel = work.visual.debug_bounds("usages-popup").unwrap();
    let anchor = work.update(|view, window, cx| view.caret_anchor_rect(4, window, cx).unwrap().0);
    assert!(f32::from(panel.origin.y) >= anchor.y + anchor.height);
    assert!(work.visual.debug_bounds("usages-popup-row-0").is_some());
    work.popup(|p| {
        let file = &p.model.files[0];
        assert_eq!(file.label.as_ref(), "a.ts");
        assert_eq!(file.usages[0].line + 1, 2);
        assert_eq!(file.usages[0].kind, Some(tempest_syntax::UsageKind::Write));
        let usage = &file.usages[0];
        assert_eq!(usage.preview.as_ref(), "count++;");
        assert_eq!(&usage.preview[usage.preview_match.clone()], "count");
    });
}

#[gpui::test]
fn arrows_and_page_keys_move_the_selection_and_enter_jumps(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, SOURCE);
    let other = work.write("b.ts", &"count;\n".repeat(30));
    work.keys(OPEN);
    work.answer(work.hits(&other, 30));
    let selected = |w: &Workbench| w.read(|v| v.popup.as_ref().unwrap().state.selected.unwrap());
    assert_eq!(selected(&work), 0);
    work.keys("down");
    assert_eq!(selected(&work), 1);
    work.keys("pagedown");
    assert!(selected(&work) > 1);
    work.keys("pageup up");
    assert_eq!(selected(&work), 0);
    work.keys("down enter");
    work.until(|w| w.read(|v| v.documents.active().unwrap().path.ends_with("b.ts")));
    work.read(|view| {
        assert!(view.popup.is_none());
        assert!(view.editor_focused());
        let selection = view.documents.active().unwrap().selections.selections[0];
        assert_eq!((selection.anchor, selection.head), (7, 12));
    });
}

#[gpui::test]
fn enter_on_a_usage_in_the_active_file_jumps_there(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, SOURCE);
    work.keys(OPEN);
    work.answer(json!([location(&work.origin(), 1, 0)]));
    work.keys("enter");
    work.read(|view| {
        assert!(view.popup.is_none());
        let selection = view.documents.active().unwrap().selections.selections[0];
        assert_eq!((selection.anchor, selection.head), (15, 20));
    });
}

#[gpui::test]
fn the_first_hundred_usages_show_then_enter_adds_the_next_hundred(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, SOURCE);
    let other = work.write("b.ts", &"count;\n".repeat(250));
    work.keys(OPEN);
    work.answer(work.hits(&other, 250));
    work.popup(|p| {
        assert_eq!(p.rows.len(), 101);
        assert!(matches!(p.rows[100], PopupRow::More(150)));
    });
    work.keys("up enter");
    work.popup(|p| {
        assert_eq!(p.rows.len(), 201);
        assert!(matches!(
            p.rows[100],
            PopupRow::Usage {
                occurrence: 100,
                ..
            }
        ));
        assert!(matches!(p.rows[200], PopupRow::More(50)));
    });
    assert_eq!(
        work.read(|v| v.popup.as_ref().unwrap().state.selected),
        Some(100)
    );
}

#[gpui::test]
fn no_usages_shows_the_message_and_escape_restores_editor_focus(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, SOURCE);
    work.keys(OPEN);
    work.answer(json!([]));
    work.popup(|p| assert_eq!(p.model.status.message(), Some("No usages found")));
    work.keys("escape");
    assert!(work.read(|v| v.popup.is_none() && v.editor_focused()));
}

#[gpui::test]
fn closing_the_popup_while_waiting_sends_cancel_request(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, SOURCE);
    work.keys(OPEN);
    let request = work.message("textDocument/references");
    work.keys("escape");
    let cancel = work.message("$/cancelRequest");
    assert_eq!(cancel["params"]["id"], request["id"]);
    assert!(work.read(|v| v.popup.is_none()));
}

#[gpui::test]
fn the_popup_flips_above_the_caret_when_there_is_no_room_below(cx: &mut TestAppContext) {
    let source = format!("{SOURCE}{}", "count;\n".repeat(60));
    let mut work = Workbench::open(cx, &source);
    let path = work.origin();
    work.update(|view, _, cx| {
        view.select_at(source.len() - 7, false, false, cx);
    });
    work.visual.run_until_parked();
    work.keys(OPEN);
    work.answer(json!(
        (2..25)
            .map(|line| location(&path, line, 0))
            .collect::<Vec<_>>()
    ));
    let panel = work.visual.debug_bounds("usages-popup").unwrap();
    let anchor = work.update(|view, window, cx| {
        view.caret_anchor_rect(source.len() - 7, window, cx)
            .unwrap()
            .0
    });
    assert!(f32::from(panel.bottom()) <= anchor.y);
}

#[gpui::test]
fn cmd_alt_f7_while_composing_commits_the_mark_first(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, SOURCE);
    work.update(|view, window, cx| {
        view.replace_and_mark_text_in_range(Some(4..9), "tiếng", None, window, cx);
        assert!(view.composition().is_some());
    });
    work.keys(OPEN);
    work.answer(json!([]));
    assert!(work.read(|view| view.composition().is_none() && view.line_input.is_none()));
    work.popup(|p| assert_eq!(p.model.query.symbol, "tiếng"));
}
