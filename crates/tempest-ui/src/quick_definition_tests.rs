use crate::{
    foundation::Foundation,
    state::{
        lsp::tests::{Fixture, runtime},
        quick_definition::Status,
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{
    Entity, EntityInputHandler, Modifiers, ScrollDelta, ScrollEvent, TestAppContext,
    VisualTestContext, point, size,
};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const ORIGIN: &str = "const result = target();\n";
const CARET: usize = 16;
const TARGET: &str =
    "/** Documented declaration. */\nexport function target() {\n    return 42;\n}\n";
const DEFINITION: &str = "textDocument/definition";

struct Harness {
    fixture: Fixture,
    owner: Entity<Foundation>,
    visual: VisualTestContext,
}

impl Harness {
    fn new(cx: &mut TestAppContext) -> Self {
        Self::setup(cx, "a.ts", false)
    }

    fn setup(cx: &mut TestAppContext, origin: &str, symlink: bool) -> Self {
        cx.executor().allow_parking();
        let mut fixture = Fixture::new(false);
        fixture.environment.request_timeout = Duration::from_secs(15);
        let script = fs::read_to_string(&fixture.server)
            .unwrap()
            .replace(
                "capabilities={}",
                "capabilities=dict(definitionProvider=True)",
            )
            .replace(
                "    if method in ('textDocument/didOpen',",
                "        send(dict(method='$/progress', params=dict(token='load', value=dict(kind='end'))))\n    if method in ('textDocument/didOpen',",
            )
            .replace(
                "while True:\n    length = None",
                "held = []\nwhile True:\n    length = None",
            )
            .replace(
                "    if method == 'textDocument/didSave':",
                r#"    if method == 'textDocument/definition':
        with open(log + '.definition') as answer: result = json.load(answer)
        reply = dict(id=message['id'], result=result)
        if os.path.exists(log + '.hold'): held.append(reply)
        else: send(reply)
    if method == 'textDocument/didSave':
        for reply in held: send(reply)
        held.clear()
    if method == 'unused-save':"#,
            );
        fs::write(&fixture.server, script).unwrap();
        let root = if symlink {
            let link = fixture.temp.path().join("linked-project");
            std::os::unix::fs::symlink(&fixture.root, &link).unwrap();
            link
        } else {
            fixture.root.clone()
        };
        let path = root.join(origin);
        fs::write(&path, ORIGIN).unwrap();
        fs::write(root.join("target.ts"), TARGET).unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(crate::state::theme::Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
            app.bind_keys(crate::actions::key_bindings(app));
            crate::project_switch::install(fixture.temp.path().join("recent"), &root, |_| {}, app);
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.lsp_environment = fixture.environment.clone();
            view.open_project(root.clone(), cx);
            view.begin_folder_trust(fixture.temp.path().join("trust"), cx);
            view.open_document(path, cx);
            view.focus_editor(window, cx);
            view
        });
        let mut h = Self {
            fixture,
            owner: window.root(cx).unwrap(),
            visual: VisualTestContext::from_window(window.into(), cx),
        };
        h.answer(json!([location(&root.join("target.ts"), 1, 16)]));
        h.until(|h| h.read(Foundation::trust_dialog_visible));
        h.owner
            .update(&mut h.visual, |view, cx| view.answer_folder_trust(true, cx));
        h.visual.update(|window, _| window.activate_window());
        h.until(|h| {
            h.read(|view| {
                view.documents.active().is_some_and(|doc| {
                    doc.buffer.is_some()
                        && (!origin.ends_with(".ts")
                            || (view.language_server_ready()
                                && !doc.diagnostics.entries.is_empty()))
                })
            })
        });
        h.select(CARET);
        h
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
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            self.draw();
            if ready(self) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "Definition wait timed out (server ready {}, status {:?}, requests {})",
                self.read(Foundation::language_server_ready),
                self.status(),
                self.messages(DEFINITION).len()
            );
            std::thread::yield_now();
        }
    }

    fn select(&mut self, byte: usize) {
        self.owner.update(&mut self.visual, |view, cx| {
            view.select_at(byte, false, false, cx)
        });
        self.draw();
    }

    fn caret(&self) -> usize {
        self.read(|view| view.documents.active().unwrap().selections.selections[0].head)
    }

    fn text(&self) -> String {
        self.read(|view| {
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .to_string()
        })
    }

    fn answer(&self, value: Value) {
        fs::write(
            self.fixture.log.with_extension("jsonl.definition"),
            value.to_string(),
        )
        .unwrap();
    }

    fn press(&mut self, keys: &str) {
        self.visual.simulate_keystrokes(keys);
        self.draw();
    }

    fn messages(&self, method: &str) -> Vec<Value> {
        self.fixture
            .messages()
            .into_iter()
            .filter(|message| message["method"] == method)
            .collect()
    }

    fn hold(&mut self) {
        fs::write(self.fixture.log.with_extension("jsonl.hold"), "").unwrap();
        self.press("alt-space");
        self.until(|h| h.messages(DEFINITION).len() == 1);
        assert_eq!(self.status(), Some(Status::Loading));
    }

    fn release(&mut self) {
        fs::remove_file(self.fixture.log.with_extension("jsonl.hold")).unwrap();
        self.owner.update(&mut self.visual, |view, cx| {
            view.language_server_saved(view.documents.active.unwrap(), cx);
        });
    }

    fn status(&self) -> Option<Status> {
        self.read(|view| {
            view.quick_definition
                .as_ref()
                .map(|peek| peek.session.status)
        })
    }

    fn wait_for(&mut self, status: Status) {
        self.until(|h| h.status() == Some(status));
        self.draw();
        assert!(self.visual.debug_bounds("quick-definition").is_some());
    }

    fn show(&mut self) {
        self.press("alt-space");
        self.wait_for(Status::Ready);
    }

    fn shown<T>(&self, f: impl FnOnce(&crate::state::quick_definition::Loaded) -> T) -> T {
        self.read(|view| {
            f(view
                .quick_definition
                .as_ref()
                .unwrap()
                .session
                .shown()
                .unwrap())
        })
    }

    fn open(&mut self, path: PathBuf) {
        self.owner.update(&mut self.visual, |view, cx| {
            view.open_document(path.clone(), cx)
        });
        self.until(|h| {
            h.read(|view| {
                view.documents
                    .active()
                    .is_some_and(|doc| doc.path == path && doc.buffer.is_some())
            })
        });
    }

    fn long_target(&self, rows: usize, target_row: usize) {
        let mut source = String::from("export function large() {\n");
        for row in 1..rows - 1 {
            source.push_str(&format!("    field{row}();\n"));
        }
        source.push_str("}\n");
        let path = self.fixture.root.join("target.ts");
        fs::write(&path, source).unwrap();
        self.answer(json!([location(&path, target_row, 4)]));
    }

    fn top(&self) -> usize {
        self.read(|view| {
            let peek = view.quick_definition.as_ref().unwrap();
            let offset = -f32::from(peek.scroll.0.borrow().base_handle.offset().y);
            (offset / peek.line_height.get()).round() as usize
        })
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        if let Some(session) = self.owner.update(&mut self.visual, |view, _| {
            view.take_language_server_for_shutdown()
        }) {
            runtime().block_on(session.shutdown());
        }
        self.visual.run_until_parked();
    }
}

fn location(path: &Path, line: usize, character: usize) -> Value {
    let uri = tempest_lsp::sync::path_to_uri(path).unwrap();
    let start = json!({"line":line,"character":character});
    json!({"uri":uri,"range":{"start":start,"end":start}})
}

#[gpui::test]
fn option_space_shows_loading_then_the_definition_source(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.hold();
    assert!(h.visual.debug_bounds("quick-definition-loading").is_some());
    h.release();
    h.wait_for(Status::Ready);
    h.shown(|loaded| assert_eq!(loaded.buffer.to_string(), TARGET));
    let requests = h.messages(DEFINITION);
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["params"]["position"]["character"], CARET);
    assert_eq!(h.text(), ORIGIN);
}

#[gpui::test]
fn command_y_is_an_alias(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.press("cmd-y");
    h.wait_for(Status::Ready);
    assert_eq!(h.messages(DEFINITION).len(), 1);
}

#[gpui::test]
fn target_is_visible_and_uses_syntax_and_occurrence_colors(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.long_target(1000, 512);
    h.show();
    h.shown(|loaded| {
        assert_eq!(loaded.target_row, 512);
        assert!(!loaded.peek.spans.is_empty());
        assert_eq!(
            loaded
                .buffer
                .slice(loaded.peek.name.clone().unwrap())
                .unwrap()
                .to_string(),
            "field512"
        );
    });
    let target = h.visual.debug_bounds("quick-definition-row-512").unwrap();
    let body = h.visual.debug_bounds("quick-definition-source").unwrap();
    assert!(body.contains(&target.center()));
    h.visual.update(|window, app| {
        let c = &app.global::<ThemeAdapter>().theme.color;
        assert!(window.painted_quads().iter().any(|quad| {
            quad.background == color(c.editor_occurrence).into()
                && quad.border_color == color(c.editor_occurrence_border)
                && target
                    .scale(window.scale_factor())
                    .contains(&quad.bounds.center())
        }));
    });
}

#[gpui::test]
fn the_full_definition_range_highlights_a_quoted_property(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let path = h.fixture.root.join("target.ts");
    let source = "const prefix = '😀'; const obj = { \"display-name\": 1 };";
    fs::write(&path, source).unwrap();
    let start = source.find('"').unwrap();
    let end = start + "\"display-name\"".len();
    let mut target = location(&path, 0, source[..start].encode_utf16().count());
    target["range"]["end"]["character"] = json!(source[..end].encode_utf16().count());
    h.answer(json!([target]));
    h.show();
    h.shown(|loaded| assert_eq!(loaded.peek.name, Some(start..end)));
    let row = h.visual.debug_bounds("quick-definition-row-0").unwrap();
    h.visual.update(|window, app| {
        let c = &app.global::<ThemeAdapter>().theme.color;
        assert!(window.painted_quads().iter().any(|quad| {
            quad.background == color(c.editor_occurrence).into()
                && row
                    .scale(window.scale_factor())
                    .contains(&quad.bounds.center())
        }));
    });
}

#[gpui::test]
fn a_module_target_on_a_comment_colors_the_fallback_window(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let path = h.fixture.root.join("target.ts");
    let comment = "// Module documentation";
    let source = format!("{comment}\n{}", "export const value = 42;\n".repeat(12));
    fs::write(&path, &source).unwrap();
    h.answer(json!([location(&path, 0, 0)]));
    h.show();
    h.shown(|loaded| {
        assert_eq!(loaded.peek.rows, 0..9);
        assert!(loaded.peek.spans.iter().any(|span| {
            span.range == (0..comment.len()) && span.token == tempest_syntax::Token::Comment
        }));
        assert!(
            loaded
                .peek
                .spans
                .iter()
                .any(|span| span.token == tempest_syntax::Token::Keyword)
        );
        assert!(
            loaded
                .peek
                .spans
                .iter()
                .all(|span| span.range.end <= loaded.buffer.line_to_byte(9))
        );
    });
}

#[gpui::test]
fn unopened_target_is_read_on_the_background_executor(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.show();
    assert!(h.read(|view| {
        let peek = view.quick_definition.as_ref().unwrap();
        peek.read_on_background && view.documents.tabs.len() == 1
    }));
    h.shown(|loaded| assert_eq!(loaded.buffer.to_string(), TARGET));
}

#[gpui::test]
fn open_target_uses_the_unsaved_buffer(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let origin = h.read(|view| view.documents.active().unwrap().path.clone());
    let path = h.fixture.root.join("target.ts").canonicalize().unwrap();
    h.open(path.clone());
    h.select(TARGET.find("42").unwrap());
    h.visual.simulate_input("9");
    h.draw();
    assert!(h.text().contains("942"));
    h.open(origin);
    h.select(CARET);
    h.show();
    h.shown(|loaded| assert!(loaded.buffer.to_string().contains("942")));
    assert_eq!(fs::read_to_string(path).unwrap(), TARGET);
}

#[gpui::test]
fn header_shows_project_relative_path_and_one_based_line(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.show();
    h.shown(|loaded| assert_eq!(loaded.label, "target.ts:2"));
    assert!(h.visual.debug_bounds("quick-definition-header").is_some());
}

#[gpui::test]
fn header_is_relative_through_a_symlinked_project_root(cx: &mut TestAppContext) {
    let mut h = Harness::setup(cx, "a.ts", true);
    h.show();
    h.shown(|loaded| assert_eq!(loaded.label, "target.ts:2"));
}

#[gpui::test]
fn empty_answer_shows_no_definition(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.answer(json!([]));
    h.press("alt-space");
    h.wait_for(Status::Empty);
    assert!(h.visual.debug_bounds("quick-definition-empty").is_some());
}

#[gpui::test]
fn unreadable_source_has_a_distinct_message(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let path = h.fixture.root.join("unreadable.ts");
    fs::create_dir(&path).unwrap();
    h.answer(json!([location(&path, 0, 0)]));
    h.press("alt-space");
    h.wait_for(Status::Unreadable);
    assert!(
        h.visual
            .debug_bounds("quick-definition-unreadable")
            .is_some()
    );
}

#[gpui::test]
fn arrow_keys_scroll_one_row_without_moving_the_caret(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.long_target(84, 40);
    h.show();
    let start = h.top();
    assert!(start > 0);
    h.press("down");
    assert_eq!(h.top(), start + 1);
    h.press("up");
    assert_eq!(h.top(), start);
    assert_eq!(h.caret(), CARET);
}

#[gpui::test]
fn home_and_end_scroll_to_the_excerpt_edges(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.long_target(84, 40);
    h.show();
    h.press("home");
    assert_eq!(h.top(), 0);
    h.press("end");
    let visible = h.read(|view| view.quick_definition.as_ref().unwrap().visible_rows.get());
    assert_eq!(h.top(), 84 - visible);
    assert_eq!(h.caret(), CARET);
}

#[gpui::test]
fn page_keys_scroll_by_the_visible_row_count(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.long_target(120, 40);
    h.show();
    let start = h.top();
    let visible = h.read(|view| view.quick_definition.as_ref().unwrap().visible_rows.get());
    h.press("pagedown");
    assert_eq!(h.top(), start + visible);
    h.press("pageup");
    assert_eq!(h.top(), start);
    assert_eq!(h.caret(), CARET);
}

#[gpui::test]
fn wheel_scrolls_the_excerpt_and_keys_continue_from_its_offset(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.long_target(84, 40);
    h.show();
    let start = h.top();
    let position = h
        .visual
        .debug_bounds("quick-definition-source")
        .unwrap()
        .center();
    let line_height = h.read(|view| view.quick_definition.as_ref().unwrap().line_height.get());
    h.visual
        .simulate_mouse_move(position, None, Modifiers::default());
    h.visual.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(length(0.), length(-line_height * 3.))),
        ..Default::default()
    });
    h.draw();
    assert_eq!(h.top(), start + 3);
    h.press("down");
    assert_eq!(h.top(), start + 4);
    assert_eq!(h.caret(), CARET);
}

#[gpui::test]
fn escape_closes_without_moving_the_caret(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.show();
    h.press("escape");
    assert_eq!(h.status(), None);
    assert_eq!(h.caret(), CARET);
}

#[gpui::test]
fn right_closes_and_moves_the_caret(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.show();
    h.press("right");
    assert_eq!(h.caret(), CARET + 1);
    assert_eq!(h.status(), None);
}

#[gpui::test]
fn copy_dismisses_and_still_copies_the_current_line(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.show();
    h.press("cmd-c");
    assert_eq!(h.status(), None);
    assert_eq!(h.caret(), CARET);
    h.visual.update(|_, app| {
        assert_eq!(
            app.read_from_clipboard().unwrap().text().as_deref(),
            Some(ORIGIN)
        );
    });
}

#[gpui::test]
fn typing_closes_and_inserts_the_letter(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.show();
    h.press("x");
    let mut expected = ORIGIN.to_owned();
    expected.insert(CARET, 'x');
    assert_eq!(h.text(), expected);
    assert_eq!(h.status(), None);
}

#[gpui::test]
fn escape_while_composing_leaves_the_popup_to_the_platform_input_handler(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.show();
    h.visual.update(|window, app| {
        h.owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "tiế", None, window, cx);
        });
    });
    h.press("escape");
    assert_eq!(h.status(), Some(Status::Ready));
    assert!(h.read(|view| view.composition().is_some()));
    h.visual.update(|window, app| {
        h.owner.update(app, |view, cx| {
            view.replace_text_in_range(None, "", window, cx)
        });
    });
    h.draw();
    assert!(h.read(|view| view.composition().is_none()));
    assert_eq!(h.status(), Some(Status::Ready));
    assert_eq!(h.text(), ORIGIN);
}

#[gpui::test]
fn a_thousand_row_definition_builds_only_a_viewport_of_rows(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.long_target(1000, 512);
    h.show();
    h.shown(|loaded| assert_eq!(loaded.peek.rows.len(), 1000));
    h.owner.update(&mut h.visual, |view, _| {
        view.quick_definition.as_ref().unwrap().built_rows.set(0)
    });
    h.draw();
    let count = h.read(|view| view.quick_definition.as_ref().unwrap().built_rows.get());
    assert!((1..=20).contains(&count), "built {count} rows");
}

#[gpui::test]
fn a_minified_target_builds_one_clipped_row(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let path = h.fixture.root.join("target.ts");
    let source = format!("export const value = '{}';", "x".repeat(200_000));
    fs::write(&path, source).unwrap();
    h.answer(json!([location(&path, 0, 13)]));
    h.show();
    h.shown(|loaded| assert_eq!(loaded.peek.rows.len(), 1));
    let shaped = h.read(|view| {
        view.quick_definition
            .as_ref()
            .unwrap()
            .max_shaped_bytes
            .get()
    });
    assert!(shaped > 0 && shaped <= crate::state::editor::LONG_LINE_BYTES);
    assert!(h.visual.debug_bounds("quick-definition-row-0").is_some());
}

#[gpui::test]
fn popup_flips_above_when_the_caret_is_near_the_bottom(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.visual.simulate_resize(size(length(850.), length(570.)));
    h.select(ORIGIN.len());
    h.visual.simulate_input(&"\n".repeat(30));
    h.draw();
    h.long_target(50, 5);
    h.show();
    let anchor = h.visual.update(|window, app| {
        h.owner.read_with(app, |view, cx| {
            view.caret_anchor_rect(
                view.documents.active().unwrap().selections.selections[0].head,
                window,
                cx,
            )
            .unwrap()
            .0
        })
    });
    let popup = h.visual.debug_bounds("quick-definition").unwrap();
    assert!(
        f32::from(popup.bottom()) <= anchor.y,
        "{popup:?}, {anchor:?}"
    );
}

#[gpui::test]
fn click_inside_keeps_the_caret_and_click_outside_dismisses(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.show();
    let inside = h
        .visual
        .debug_bounds("quick-definition-source")
        .unwrap()
        .center();
    h.visual.simulate_click(inside, Modifiers::default());
    h.draw();
    assert_eq!(h.status(), Some(Status::Ready));
    assert_eq!(h.caret(), CARET);
    let outside =
        h.visual.debug_bounds("quick-definition").unwrap().origin - point(length(12.), length(1.));
    h.visual.simulate_click(outside, Modifiers::default());
    h.draw();
    assert_eq!(h.status(), None);
}

#[gpui::test]
fn switching_tabs_dismisses_the_popup(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.show();
    h.open(h.fixture.root.join("target.ts").canonicalize().unwrap());
    assert_eq!(h.status(), None);
}

#[gpui::test]
fn edit_while_waiting_cancels_and_rejects_the_old_answer(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.hold();
    let id = h.messages(DEFINITION)[0]["id"].clone();
    h.press("x");
    h.until(|h| {
        h.messages("$/cancelRequest")
            .iter()
            .any(|m| m["params"]["id"] == id)
    });
    h.release();
    h.until(|h| !h.messages("textDocument/didSave").is_empty());
    assert_eq!(h.status(), None);
    h.show();
    assert_eq!(h.messages(DEFINITION).len(), 2);
}

#[gpui::test]
fn restart_while_waiting_drops_the_old_generation(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.hold();
    let epoch = h.read(|view| view.lsp_epoch);
    h.owner.update(&mut h.visual, |view, cx| {
        assert!(view.restart_language_server(cx))
    });
    h.until(|h| h.read(|view| view.lsp_epoch != epoch && view.language_server_ready()));
    assert_eq!(h.status(), None);
    fs::remove_file(h.fixture.log.with_extension("jsonl.hold")).unwrap();
    h.show();
}

#[gpui::test]
fn switching_projects_drops_the_request(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.hold();
    let next = h.fixture.temp.path().join("next");
    fs::create_dir(&next).unwrap();
    h.visual.update(|window, app| {
        h.owner.update(app, |view, cx| {
            view.request_project_switch(next.clone(), window, cx)
        });
    });
    h.until(|h| h.messages("exit").len() == 1);
    assert_eq!(h.status(), None);
    assert_eq!(h.messages(DEFINITION).len(), 1);
}

#[gpui::test]
fn read_only_editor_opens_peek_and_handles_unbound_tab_and_enter(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.owner.update(&mut h.visual, |view, cx| {
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.read_only_reason = Some("Read-only test document".into());
        cx.notify();
    });
    h.draw();
    let second = h.second_target();
    h.show();
    h.press("tab");
    h.wait_for(Status::Ready);
    h.assert_target("2 of 2", SECOND_TARGET);
    h.press("shift-tab");
    h.assert_target("1 of 2", TARGET);
    h.press("tab");
    h.assert_target("2 of 2", SECOND_TARGET);
    assert_eq!(h.text(), ORIGIN);
    assert_eq!(h.caret(), CARET);
    h.press("enter");
    h.assert_editor_at(&second, "export const ".len());
    h.press("cmd-[");
    assert_eq!(h.text(), ORIGIN);
    assert_eq!(h.caret(), CARET);
}

#[gpui::test]
fn option_space_in_plain_text_shows_empty_and_never_inserts_nbsp(cx: &mut TestAppContext) {
    let mut h = Harness::setup(cx, "a.txt", false);
    h.visual.update(|window, cx| {
        let mut key = gpui::Keystroke::parse("alt-space").unwrap();
        key.key_char = Some("\u{a0}".into());
        window.dispatch_keystroke(key, cx);
    });
    h.wait_for(Status::Empty);
    assert!(h.messages(DEFINITION).is_empty());
    assert_eq!(h.text(), ORIGIN);
}

const SECOND_TARGET: &str = "export const target = 42;\n";

impl Harness {
    fn second_target(&self) -> PathBuf {
        let first = self.fixture.root.join("target.ts");
        let second = self.fixture.root.join("second.ts");
        fs::write(&second, SECOND_TARGET).unwrap();
        self.answer(json!([location(&first, 1, 16), location(&second, 0, 13)]));
        second.canonicalize().unwrap()
    }

    fn assert_target(&mut self, counter: &str, source: &str) {
        assert!(
            self.visual
                .debug_bounds("quick-definition-counter")
                .is_some()
        );
        assert_eq!(
            self.read(|view| view.quick_definition.as_ref().unwrap().session.counter()),
            Some(counter.to_owned())
        );
        self.shown(|loaded| assert_eq!(loaded.buffer.to_string(), source));
    }

    fn click_control(&mut self, name: &'static str) {
        let bounds = self.visual.debug_bounds(name).expect(name);
        self.visual
            .simulate_click(bounds.center(), Modifiers::default());
        self.draw();
    }

    fn disk_reads(&self) -> usize {
        self.read(|view| {
            view.quick_definition
                .as_ref()
                .unwrap()
                .disk_reads
                .load(std::sync::atomic::Ordering::Relaxed)
        })
    }

    fn assert_editor_at(&mut self, path: &Path, byte: usize) {
        self.until(|h| h.read(|view| view.documents.active().is_some_and(|doc| doc.path == path)));
        assert_eq!(self.caret(), byte);
        assert_eq!(self.status(), None);
    }
}

#[gpui::test]
fn two_definitions_show_the_first_target_and_counter(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.second_target();
    h.show();
    h.assert_target("1 of 2", TARGET);
}

#[gpui::test]
fn tab_shows_the_second_definition_without_editing(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.second_target();
    h.show();
    h.press("tab");
    h.wait_for(Status::Ready);
    h.assert_target("2 of 2", SECOND_TARGET);
    assert_eq!(h.text(), ORIGIN);
    assert_eq!(h.caret(), CARET);
}

#[gpui::test]
fn shift_tab_returns_to_the_previous_definition(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.second_target();
    h.show();
    h.press("tab");
    h.wait_for(Status::Ready);
    h.press("shift-tab");
    h.assert_target("1 of 2", TARGET);
}

#[gpui::test]
fn tab_wraps_after_the_last_definition(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.second_target();
    h.show();
    h.press("tab");
    h.wait_for(Status::Ready);
    h.press("tab");
    h.assert_target("1 of 2", TARGET);
}

#[gpui::test]
fn header_chevrons_step_between_definitions(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.second_target();
    h.show();
    h.click_control("quick-definition-next");
    h.wait_for(Status::Ready);
    h.assert_target("2 of 2", SECOND_TARGET);
    h.click_control("quick-definition-previous");
    h.assert_target("1 of 2", TARGET);
    assert_eq!(h.caret(), CARET);
}

#[gpui::test]
fn targets_are_read_on_first_view_and_reused_on_return(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let second = h.second_target();
    h.show();
    assert_eq!(h.disk_reads(), 1);
    let updated = "export const target = 99;\n";
    fs::write(&second, updated).unwrap();
    h.press("tab");
    h.wait_for(Status::Ready);
    h.assert_target("2 of 2", updated);
    assert_eq!(h.disk_reads(), 2);

    fs::write(second, SECOND_TARGET).unwrap();
    h.press("shift-tab");
    h.assert_target("1 of 2", TARGET);
    h.press("tab");
    h.assert_target("2 of 2", updated);
    assert_eq!(h.disk_reads(), 2);
    assert_eq!(h.messages(DEFINITION).len(), 1);
}

#[gpui::test]
fn enter_opens_the_shown_definition_and_back_returns_to_the_origin(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let second = h.second_target();
    h.open(second.clone());
    h.open(h.fixture.root.join("a.ts").canonicalize().unwrap());
    h.select(CARET);
    h.show();
    h.press("tab");
    h.wait_for(Status::Ready);
    h.press("enter");
    h.assert_editor_at(&second, "export const ".len());
    h.press("cmd-[");
    assert_eq!(h.text(), ORIGIN);
    assert_eq!(h.caret(), CARET);
}

#[gpui::test]
fn open_button_jumps_and_back_returns_to_the_origin(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let path = h.fixture.root.join("target.ts").canonicalize().unwrap();
    h.show();
    h.click_control("quick-definition-open");
    h.assert_editor_at(&path, TARGET.find("target").unwrap());
    h.press("cmd-[");
    assert_eq!(h.text(), ORIGIN);
    assert_eq!(h.caret(), CARET);
}

#[gpui::test]
fn enter_opens_an_unopened_definition_in_a_tab(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let path = h.fixture.root.join("target.ts").canonicalize().unwrap();
    h.show();
    assert_eq!(h.read(|view| view.documents.tabs.len()), 1);
    h.press("enter");
    h.assert_editor_at(&path, TARGET.find("target").unwrap());
    assert_eq!(h.read(|view| view.documents.tabs.len()), 2);
}

#[gpui::test]
fn enter_while_the_selected_target_is_loading_leaves_the_editor_alone(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.second_target();
    h.show();
    h.visual.update(|window, cx| {
        window.dispatch_keystroke(gpui::Keystroke::parse("tab").unwrap(), cx);
        window.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx);
    });
    assert_eq!(h.status(), Some(Status::Loading));
    assert_eq!(h.text(), ORIGIN);
    assert_eq!(h.caret(), CARET);
    assert_eq!(h.read(|view| view.documents.tabs.len()), 1);
    h.wait_for(Status::Ready);
    h.assert_target("2 of 2", SECOND_TARGET);
}

#[gpui::test]
fn enter_cannot_navigate_from_a_stale_peek_origin(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.show();
    h.visual.update(|window, app| {
        h.owner.update(app, |view, _| {
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            doc.selections = tempest_text::SelectionSet::caret(CARET + 1);
        });
        window.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), app);
    });
    h.draw();
    assert_eq!(h.caret(), CARET + 1);
    assert_eq!(h.text(), ORIGIN);
    assert_eq!(h.read(|view| view.documents.tabs.len()), 1);
    assert_eq!(h.status(), None);
}

#[gpui::test]
fn the_quick_definition_scenes_require_the_expected_preview_and_visible_hint_coverage(
    cx: &mut TestAppContext,
) {
    use crate::state::scenes::InsightScene;

    let mut h = Harness::new(cx);
    let path = h.fixture.root.join("src/insight/peek.ts");
    let shapes = path.with_file_name("shapes.ts");
    let source = include_str!("../../../fixtures/ts-sample/src/insight/peek.ts");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, source).unwrap();
    fs::write(
        &shapes,
        include_str!("../../../fixtures/ts-sample/src/insight/shapes.ts"),
    )
    .unwrap();
    h.open(path.canonicalize().unwrap());
    h.until(|h| {
        h.read(|view| {
            view.language_server_settled()
                && view.documents.active().is_some_and(|doc| {
                    !doc.viewport.borrow().visible.is_empty()
                        && view.lsp_attached.contains_key(&doc.id)
                })
        })
    });

    for (scene, anchor, answer, status, selector) in [
        (
            InsightScene::QuickDefinition,
            source.find("formatSize(5)").unwrap() + 1,
            json!([location(&shapes, 1, 16)]),
            Status::Ready,
            "quick-definition-header",
        ),
        (
            InsightScene::QuickDefinitionMulti,
            source.find("manifest: Manifest").unwrap() + "manifest: M".len(),
            json!([location(&shapes, 13, 17), location(&shapes, 17, 17)]),
            Status::Ready,
            "quick-definition-counter",
        ),
        (
            InsightScene::QuickDefinitionEmpty,
            source.find(" + 1").unwrap() + " + ".len(),
            json!([]),
            Status::Empty,
            "quick-definition-empty",
        ),
    ] {
        h.answer(answer);
        h.visual.update(|window, app| {
            h.owner.update(app, |view, cx| {
                view.document_scene_ready = false;
                let doc = view
                    .documents
                    .get_mut(view.documents.active.unwrap())
                    .unwrap();
                doc.inlay_hints.clear();
                view.arrange_insight_scene(scene, window, cx);
                assert!(!view.document_scene_ready);
                assert!(!view.insight_scene_ready(scene));
                let doc = view
                    .documents
                    .get_mut(view.documents.active.unwrap())
                    .unwrap();
                doc.inlay_hints.replace(0..source.len(), Vec::new());
                view.arrange_insight_scene(scene, window, cx);
                assert!(!view.insight_scene_ready(scene));
            });
        });
        assert!(h.read(|view| view.document_scene_ready), "{scene:?}");
        h.wait_for(status);
        assert_eq!(h.caret(), anchor);
        assert!(h.visual.debug_bounds(selector).is_some());
        if scene == InsightScene::QuickDefinition {
            h.shown(|loaded| {
                assert_eq!(loaded.label, "src/insight/shapes.ts:2");
                assert_eq!(loaded.peek.rows.start, 0);
            });
        }
        h.owner.update(&mut h.visual, |view, _| {
            assert!(view.insight_scene_ready(scene));
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            doc.inlay_hints.replace(0..1, Vec::new());
            assert!(!view.insight_scene_ready(scene));
        });
    }
}

fn raw_key(h: &mut Harness, key: &str) {
    // The platform IME owns keys while a mark is open; send the key without
    // GPUI's synthetic test-only character input.
    h.visual.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke {
            key: key.into(),
            key_char: None,
            modifiers: Modifiers::default(),
        },
        is_held: false,
        prefer_character_input: false,
    });
    h.draw();
}

#[gpui::test]
fn enter_and_tab_while_composing_neither_open_nor_step_the_definitions(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.second_target();
    h.show();
    h.visual.update(|window, app| {
        h.owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "tiế", None, window, cx);
        });
    });
    h.draw();
    for key in ["enter", "tab"] {
        raw_key(&mut h, key);
        assert_eq!(h.status(), Some(Status::Ready), "{key}");
        assert_eq!(
            h.read(|view| view.quick_definition.as_ref().unwrap().session.counter()),
            Some("1 of 2".to_owned()),
            "{key}"
        );
        assert!(h.read(|view| view.composition().is_some()), "{key}");
        assert!(
            h.read(|view| view.documents.active().unwrap().path.ends_with("a.ts")),
            "{key}"
        );
        assert_eq!(h.text(), ORIGIN, "{key}");
    }
    h.visual.update(|window, app| {
        h.owner.update(app, |view, cx| {
            view.replace_text_in_range(None, "tiế", window, cx)
        });
    });
    h.draw();
    let mut expected = ORIGIN.to_owned();
    expected.insert_str(CARET, "tiế");
    assert_eq!(h.text(), expected);
    assert!(h.read(|view| view.composition().is_none()));
}

#[gpui::test]
fn an_answer_for_a_peek_closed_by_a_caret_move_does_not_reach_the_next_peek(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(cx);
    let second = h.second_target();
    h.hold();
    h.select(6);
    assert_eq!(h.status(), None);
    h.answer(json!([location(&second, 0, 13)]));
    h.release();
    h.until(|h| !h.messages("textDocument/didSave").is_empty());
    h.show();
    assert_eq!(h.messages(DEFINITION).len(), 2);
    assert_eq!(
        h.read(|view| view.quick_definition.as_ref().unwrap().session.counter()),
        None
    );
    h.shown(|loaded| assert_eq!(loaded.buffer.to_string(), SECOND_TARGET));
    assert_eq!(h.caret(), 6);
}

#[gpui::test]
fn a_package_declaration_file_is_read_from_disk_with_a_relative_header(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let package = h.fixture.root.join("node_modules/widget");
    fs::create_dir_all(&package).unwrap();
    let declaration = "export declare class Widget {\n    size: number;\n}\n/** Make one. */\nexport declare function target(): Widget;\n";
    let path = package.join("index.d.ts");
    fs::write(&path, declaration).unwrap();
    h.answer(json!([location(&path, 4, 24)]));
    h.show();
    h.shown(|loaded| {
        assert_eq!(loaded.buffer.to_string(), declaration);
        assert_eq!(loaded.label, "node_modules/widget/index.d.ts:5");
    });
    assert!(h.read(|view| view.documents.tabs.len() == 1));
    h.press("enter");
    h.assert_editor_at(
        &path.canonicalize().unwrap(),
        declaration.find("target").unwrap(),
    );
}
